//! Automation use cases: page presses and the schedule go to the background lanes; programmatic runs
//! off the frame.
//!
//! What needs an engine takes two steps. The engine, which the conversations share, is waited for on the
//! engine lane, in short turns between the reads of that lane, so a slow start holds up no window, no
//! approval and no conversation. The run is recorded, staged and steered on the automation lane, in order
//! with every other ledger change. The application holds the engine, never a window: closing the
//! window a run was started from changes nothing.

use std::sync::Weak;
use std::time::Duration;

use codepuppy_automation::{
    AutomationService, InFlightCloudWishSet, LinkedCloudJob, ReportCache, RunFailureReason, RunPhase, RunSheet,
    SchedulePollStep, StartFacts,
};
use codepuppy_cloud::JobStatus;
use codepuppy_contracts::entities::{AutomationId, EnginePurpose, StagedPromptRef};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use codepuppy_models::ChatChoice;
use codepuppy_session::timeline::PartPayload;
use feature_automation::{Row, RunRef, SideView, TaskFilter};

use self::automation_wakes::ScheduledWakes;
use self::changes::Changes;
use self::cloud::CloudDesk;
use self::login::LoginSwitch;
use self::page::{NewTask, Press, TaskPage};
use self::sidecar_answers::linked;
use super::models::saved_default;
use super::system::alerts::Alert;
use super::use_cases::HostEffect;
use super::*;
use crate::composition::engine::{EngineAnswer, EngineDemand, EngineHold, EnginePoll, StartingEngine};

mod changes;
mod in_cloud;
mod login;
mod model;
pub(crate) mod page;
mod run_sheet;

/// How long one turn waits for an engine that starts, before the engine lane goes on.
const ENGINE_TURN: Duration = Duration::from_millis(100);

/// What a run asks the engine for.
#[derive(Clone, Copy)]
pub(super) enum EngineAsk {
    /// A run starts: the engine has to call models the way the account does now.
    Start(ActivationPolicy, ActivationReason),
    /// A run it already has is looked up or stopped: the engine that runs will do.
    AtWork(ActivationPolicy, ActivationReason),
}

impl EngineAsk {
    /// What to ask `engine` for; `None` when it can be used as it is.
    fn demand(self, engine: &LazyEngine) -> Option<EngineDemand> {
        match self {
            Self::AtWork(..) if engine.is_running(EnginePurpose::Interactive) => None,
            Self::Start(policy, reason) | Self::AtWork(policy, reason) => {
                Some(EngineDemand::automation(policy, reason))
            }
        }
    }
}

/// A request for an engine that starts. It is withdrawn once nobody waits for it any more.
struct EngineWait {
    engine: Arc<LazyEngine>,
    starting: StartingEngine,
}

impl Drop for EngineWait {
    fn drop(&mut self) {
        self.engine.cancel(&self.starting);
    }
}

/// Where a request for the engine stands.
enum EngineStep {
    Held(EngineHold),
    Waiting(EngineWait),
    Offline,
}

impl EngineStep {
    fn ask(engine: Arc<LazyEngine>, demand: EngineDemand) -> Self {
        match engine.request(LeaseOwner::Application, demand) {
            Ok(EngineAnswer::Ready(held)) => Self::Held(EngineHold::new(engine, held)),
            Ok(EngineAnswer::Starting(starting)) => Self::wait(EngineWait { engine, starting }),
            Err(_) => Self::Offline,
        }
    }

    /// One turn of waiting. The request's own deadline ends the last one.
    fn wait(wait: EngineWait) -> Self {
        std::thread::sleep(ENGINE_TURN);
        match wait.engine.poll(&wait.starting) {
            EnginePoll::Starting => Self::Waiting(wait),
            EnginePoll::Ready(held) => Self::Held(EngineHold::new(Arc::clone(&wait.engine), held)),
            EnginePoll::Failed(_) => Self::Offline,
        }
    }
}

pub(super) type LedgerChange =
    Box<dyn FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<(), AutomationError> + Send>;
pub(super) type Settled = Box<
    dyn FnOnce(&mut Own<'_, AutomationScope>, &mut Effects, Result<(), AutomationError>) -> Option<HostError> + Send,
>;

/// Hears what was read from an engine; `None` where nobody answered.
type Heard<T> = Box<dyn FnOnce(&mut Own<'_, AutomationScope>, &mut Effects, Option<T>) -> Option<HostError> + Send>;

/// A change of the automations that is made in the background.
pub(super) struct AutomationJob {
    pub(super) window: Option<WindowId>,
    /// The press of the window it is for, which waits until it ended.
    pub(super) press: Option<Press>,
    pub(super) change: LedgerChange,
    /// Hears how the change went; a failure it returns shows in the window.
    pub(super) settled: Settled,
}

impl AutomationJob {
    /// `press` in `window`, which shows why it failed.
    pub(super) fn pressed(
        window: WindowId,
        press: Press,
        change: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<(), AutomationError>
        + Send
        + 'static,
    ) -> Self {
        let settled =
            |_: &mut Own<'_, AutomationScope>, _: &mut Effects, result: Result<(), AutomationError>| failure_of(result);
        Self { window: Some(window), press: Some(press), change: Box::new(change), settled: Box::new(settled) }
    }

    /// Something nobody in particular asked for.
    pub(super) fn unasked(
        change: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<(), AutomationError>
        + Send
        + 'static,
    ) -> Self {
        Self { window: None, press: None, change: Box::new(change), settled: Box::new(|_, _, _| None) }
    }
}

fn failure_of(result: Result<(), AutomationError>) -> Option<HostError> {
    result.err().map(HostError::from)
}

/// The report of a run that a window wants to see, and where it can be read.
struct ReportAsked {
    window: WindowId,
    automation: AutomationId,
    engine: Arc<LazyEngine>,
    session: SessionId,
    report: PreviewResourceRef,
}

impl ReportAsked {
    /// The text of the report as the engine that ran it has it. The outer `None`: nobody answered.
    fn read(&self) -> Option<Option<String>> {
        let history = self.engine.run_history(&self.session)?;
        let PreviewResourceRef::RichBlock { message_id, part_id } = &self.report else { return Some(None) };
        let message = history.messages.into_iter().find(|message| message.id == *message_id);
        let part = message.and_then(|message| message.parts.into_iter().find(|part| part.id == *part_id));
        Some(match part.map(|part| part.payload) {
            Some(PartPayload::Text(part)) => Some(part.text),
            _ => None,
        })
    }
}

/// The automation domain; page presses change it on the background lane.
pub(super) struct AutomationScope {
    host: Arc<Mutex<AutomationHost>>,
    /// The automation state after its last change, for pages and readers.
    view: AutomationView,
    /// The reports of runs that were read from the engine, freed with their window, task or run.
    reports: ReportCache,
    /// What starts the application when something is due while it is closed; `None` for one nobody starts.
    wakes: Option<ScheduledWakes>,
    /// What starts it when the user logs in; `None` for a program that is not installed.
    login: Option<LoginSwitch>,
    /// Questions to a model that are being ended.
    ending: Vec<StagedPromptRef>,
    /// What the user changes of them, one at a time for each.
    changes: Changes,
    /// Open cloud wishes currently executing on a direct user press, excluded from concurrent background looks.
    in_flight_wishes: InFlightCloudWishSet,
    /// What is still to be recorded: no lane took it.
    unrecorded: Unrecorded,
    ids: Arc<dyn IdMintPort>,
    clock: Arc<dyn ClockPort>,
}

/// What the ledger is to say as soon as its lane has a place for that. Nobody says it a second time.
#[derive(Clone, Default)]
struct Unrecorded {
    /// How far the cloud said jobs are.
    heard: Vec<JobStatus>,
    /// When what was due got no engine, and why.
    unstarted: Vec<(UtcTimestamp, RunFailureReason)>,
}

impl Unrecorded {
    const fn is_empty(&self) -> bool {
        self.heard.is_empty() && self.unstarted.is_empty()
    }
}

/// What a window keeps of the automations.
#[derive(Default)]
pub(crate) struct AutomationWindow {
    /// The automation it selected.
    selected: Option<AutomationId>,
    /// The run it was asked to show before the automations were read.
    awaited_run: Option<AutomationRunId>,
    filter: TaskFilter,
    new: Option<NewTask>,
    page: TaskPage,
    /// The run it looks at by itself.
    sheet: Option<RunSheet>,
    tickets: u64,
    under_way: Vec<Press>,
    /// The user is to choose a folder for an automation, or for the new one (`None`).
    asks_folder: Option<Option<AutomationId>>,
    /// The second its last frame counted, while a run goes on.
    counted: Option<i64>,
    /// Strong leases for opened automation reports; dropped automatically when this window closes.
    opened_reports: Vec<(PreviewResourceRef, Arc<()>)>,
}

impl WindowPart for AutomationWindow {
    fn take_back(&mut self, left: Self, _: bool) {
        self.selected = self.selected.take().or(left.selected);
        self.awaited_run = self.awaited_run.take().or(left.awaited_run);
        if self.filter == TaskFilter::default() {
            self.filter = left.filter;
        }
        self.new = self.new.take().or(left.new.map(NewTask::taken_back));
        self.page.take_back(left.page);
        self.tickets = self.tickets.max(left.tickets);
    }
}

impl AutomationWindow {
    /// The new automation, as far as it is written.
    fn new_task(&mut self) -> &mut NewTask {
        self.new.get_or_insert_default()
    }

    fn report_token(&mut self, resource: &PreviewResourceRef) -> Weak<()> {
        if let Some((_, token)) = self.opened_reports.iter().find(|(kept, _)| kept == resource) {
            return Arc::downgrade(token);
        }
        let token = Arc::new(());
        let weak = Arc::downgrade(&token);
        self.opened_reports.push((resource.clone(), token));
        weak
    }
}

/// What the automations do for others, and for their own receipts.
pub(super) enum AutomationEffect {
    /// Record how far the cloud said these jobs are.
    JobsHeard(Vec<JobStatus>),
    /// Show the automations as the ledger has them: a change of them did not say how it ended.
    ReadBack,
    /// Show the report of a run in the window that asked for it.
    ShowReport { window: WindowId, report: PreviewResourceRef },
    /// Show what became of a run in a window that was asked for it.
    ShowRun { window: WindowId, run: AutomationRunId },
    /// Put on record that what was due then got no engine, and why.
    NotStarted(UtcTimestamp, RunFailureReason),
    /// An engine started for an automation: read its registered models before the job runs.
    EngineReady,
    /// Newly discovered cloud runs were persisted to disk: immediately finish any deferred cloud schedule wish.
    FollowCloudSchedules,
}

impl AutomationScope {
    pub(super) fn start(mut host: AutomationHost, ids: Arc<dyn IdMintPort>, clock: Arc<dyn ClockPort>) -> Self {
        host.attach_clock(Arc::clone(&clock));
        let view = host.view();
        Self {
            host: Arc::new(Mutex::new(host)),
            view,
            reports: ReportCache::default(),
            wakes: None,
            login: None,
            ending: Vec::new(),
            changes: Changes::default(),
            in_flight_wishes: InFlightCloudWishSet::default(),
            unrecorded: Unrecorded::default(),
            ids,
            clock,
        }
    }

    /// The host itself, for the threads that answer engines.
    pub(super) const fn shared(&self) -> &Arc<Mutex<AutomationHost>> {
        &self.host
    }

    /// The automations as they are after their last change.
    pub(super) const fn view(&self) -> &AutomationView {
        &self.view
    }

    /// Whether an automation that is switched on has a schedule.
    pub(super) fn has_schedule(&self) -> bool {
        self.lock().has_enabled_schedule()
    }

    /// The text of the report `resource`, while at least one window and its task and run still keep it.
    pub(super) fn report(&self, resource: &PreviewResourceRef) -> Option<&str> {
        self.reports.get(resource, self.view.service())
    }

    fn lock(&self) -> MutexGuard<'_, AutomationHost> {
        self.host.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shows the automations as the ledger has them, read on this thread.
    pub(super) fn read_back(&mut self) {
        let view = self.lock().view();
        self.view = view;
        self.prune_cached_reports();
    }

    /// [`HostCore::open_stored_automations`] on this thread. Off the frame only.
    pub(super) fn open_here(&mut self) {
        self.lock().restore(self.ids.as_ref(), self.clock.as_ref());
        self.read_back();
    }

    /// The data root was emptied, and the ledger with it.
    pub(super) fn cleared(&mut self, view: AutomationView) {
        self.view = view;
        self.reports.clear();
        self.unrecorded = Unrecorded::default();
    }

    pub(super) fn prune_cached_reports(&mut self) {
        self.reports.prune(self.view.service());
    }

    /// Follows `change` of the ledger right here.
    fn change<T>(
        &mut self,
        change: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<T, AutomationError>,
    ) -> Result<T, AutomationError> {
        let (ids, clock) = (Arc::clone(&self.ids), Arc::clone(&self.clock));
        let result = change(&mut self.lock(), ids.as_ref(), clock.as_ref());
        self.read_back();
        result
    }
}

impl AutomationScope {
    /// `job` for the automation lane, whoever is signed in by then: the ledger is the computer's. `held` is given back
    /// once the change is made.
    pub(super) fn job(&self, job: AutomationJob, held: Option<EngineHold>) -> Job<Self> {
        let AutomationJob { window, press, change, settled } = job;
        let lost = press.clone();
        let host = Arc::clone(&self.host);
        let (ids, clock) = (Arc::clone(&self.ids), Arc::clone(&self.clock));
        let work = move || -> Settle<Self> {
            let (result, view) = {
                let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
                let result = change(&mut host, ids.as_ref(), clock.as_ref());
                (result, host.view())
            };
            drop(held);
            Box::new(move |own, standing, effects| {
                // Under a later fence the state is published by the look at the ledger queued behind this.
                if standing.is_current() {
                    own.view = view;
                    own.prune_reports();
                    effects.look_again(CloudEffect::EndWithRuns);
                }
                let failure = settled(own, effects, result);
                own.end_press(window, press.as_ref());
                failure
            })
        };
        Job::on(LaneName::Automation, work).asked_in(window).within(&[]).if_lost(move |own, _, effects| {
            own.end_press(window, lost.as_ref());
            effects.look_again(AutomationEffect::ReadBack);
        })
    }

    /// Takes `step` on the engine lane, and the next one as soon as it is known where that led. What
    /// was asked for under an earlier account ends with it, as a prompt does.
    fn engine_step(job: AutomationJob, step: Box<dyn FnOnce() -> EngineStep + Send>) -> Job<Self> {
        let (window, press) = (job.window, job.press.clone());
        let work = move || -> Settle<Self> {
            let step = step();
            Box::new(move |own, standing, effects| {
                if !standing.is_current() {
                    own.end_press(window, job.press.as_ref());
                    return None;
                }
                match step {
                    EngineStep::Held(held) => {
                        effects.raise(AutomationEffect::EngineReady);
                        effects.go_on(own.job(job, Some(held)).within(&[Scope::Account, Scope::Engine]));
                    }
                    EngineStep::Waiting(wait) => {
                        effects.go_on(Self::engine_step(job, Box::new(|| EngineStep::wait(wait))));
                    }
                    EngineStep::Offline => {
                        own.end_press(window, job.press.as_ref());
                        return (job.settled)(own, effects, Err(AutomationError::EngineOffline));
                    }
                }
                None
            })
        };
        let work = Job::on(LaneName::Engine, work).asked_in(window).within(&[Scope::Account]);
        work.if_lost(move |own, _, _| own.end_press(window, press.as_ref()))
    }

    /// Takes `step` on the engine lane until the engine is there, then does `read` with it, which `settled` hears: `None`
    /// where nobody answered. A step without an answer needs no engine to be started. A window that closed waits for
    /// nothing.
    fn read_step<T: Send + 'static>(
        window: WindowId,
        step: Box<dyn FnOnce() -> Option<EngineStep> + Send>,
        read: Box<dyn FnOnce() -> Option<T> + Send>,
        settled: Heard<T>,
    ) -> Job<Self> {
        let work = move || -> Settle<Self> {
            let read = match step() {
                Some(EngineStep::Waiting(wait)) => {
                    return Box::new(move |own, standing, effects| {
                        if !standing.is_current() {
                            settled(own, effects, None);
                            return None;
                        }
                        effects.go_on(Self::read_step(
                            window,
                            Box::new(|| Some(EngineStep::wait(wait))),
                            read,
                            settled,
                        ));
                        None
                    });
                }
                Some(EngineStep::Offline) => None,
                // The engine is held until it is read.
                held => {
                    let read = read();
                    drop(held);
                    read
                }
            };
            Box::new(move |own, standing, effects| {
                let is_current = standing.is_current();
                settled(own, effects, read.filter(|_| is_current)).filter(|_| is_current)
            })
        };
        Job::on(LaneName::Engine, work).asked_in(window).within(&[Scope::Account, Scope::Window])
    }

    /// Reads the report that was asked for last, which is the one to show.
    fn report_step(asked: ReportAsked, step: Box<dyn FnOnce() -> Option<EngineStep> + Send>) -> Job<Self> {
        let ReportAsked { window, automation, .. } = &asked;
        let (window, automation, report) = (*window, automation.clone(), asked.report.clone());
        let settled = move |own: &mut Own<'_, Self>, effects: &mut Effects, read: Option<Option<String>>| {
            let Some(text) = read else { return Some(AutomationError::EngineOffline.into()) };
            // Without its text the pane says that the report cannot be shown.
            if let Some(text) = text {
                own.keep_report(window, automation, report.clone(), text);
            }
            effects.raise(AutomationEffect::ShowReport { window, report });
            None
        };
        let read = Box::new(move || asked.read());
        Self::read_step(window, step, read, Box::new(settled)).the_latest("automation.report")
    }
}

impl HostCore {
    pub(super) fn automation_effect(&mut self, effect: AutomationEffect) -> Result<(), HostError> {
        match effect {
            AutomationEffect::JobsHeard(heard) => self.cloud_jobs_heard(heard),
            AutomationEffect::ReadBack => self.automation.read_back(),
            AutomationEffect::ShowReport { window, report } => self.show_report(window, report)?,
            AutomationEffect::NotStarted(at, reason) => self.record_unstarted(at, reason),
            AutomationEffect::EngineReady => {
                self.engine_registered();
                self.sync_automation_context();
            }
            AutomationEffect::FollowCloudSchedules => {
                self.follow_cloud_schedules();
            }
            // One without a report is on the page as it ended.
            AutomationEffect::ShowRun { window, run } => {
                if self.automation.view.open_report(&run).is_ok() {
                    self.open_run_report(window, &run)?;
                }
            }
        }
        Ok(())
    }

    /// Reads the automations and reconciles unfinished runs read-only, on the automation lane.
    pub(super) fn open_stored_automations(&mut self) -> Result<(), TaskSubmitError> {
        let (host, ids) = (Arc::clone(&self.automation.host), Arc::clone(&self.automation.ids));
        let clock = Arc::clone(&self.automation.clock);
        let open = Job::on(LaneName::Automation, move || {
            let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
            host.restore(ids.as_ref(), clock.as_ref());
            let view = host.view();
            let settle: Settle<AutomationScope> = Box::new(move |own, standing, effects| {
                if standing.is_current() {
                    own.view = view;
                }
                for window in own.windows() {
                    if let Some(run) = own.window(window).and_then(|part| part.awaited_run.take()) {
                        effects.raise(AutomationEffect::ShowRun { window, run });
                    }
                }
                None
            });
            settle
        });
        self.queue(open.within(&[]).if_lost(|_, _, effects| effects.look_again(AutomationEffect::ReadBack)))
    }

    /// `window` was asked for the automation `id` and for what became of `run`, which waits until the
    /// automations are read.
    pub(super) fn show_automation(&mut self, window: WindowId, id: Option<AutomationId>, run: Option<AutomationRunId>) {
        self.own::<AutomationScope>().select_automation(window, id);
        let Some(run) = run else { return };
        let is_known = self.automation.view.service().is_some_and(|service| service.run(&run).is_some());
        if !is_known {
            if let Some(part) = self.own::<AutomationScope>().window(window) {
                part.awaited_run = Some(run);
            }
        } else if let Err(error) = self.automation_effect(AutomationEffect::ShowRun { window, run }) {
            self.windows.tell(window, error);
        }
    }

    /// Runs an automation change on the UI thread after the worker finished, and publishes it.
    fn automation_inline<T>(
        &mut self,
        act: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<T, AutomationError>,
    ) -> Result<T, AutomationError> {
        self.finish_jobs();
        self.sync_automation_context();
        self.kernel.redraw();
        let writes = Arc::clone(&self.kernel.writes);
        let _writing = writes.enter(|_| {});
        self.own::<AutomationScope>().change(act)
    }

    /// Queues an automation change on its lane; a lane that cannot take it refuses it by name.
    pub(super) fn automation_job(&mut self, job: AutomationJob) -> Result<(), HostError> {
        self.sync_automation_context();
        let job = self.automation.job(job, None);
        Ok(self.submit(job)?)
    }

    /// Shows the automations as they are now, after every change queued before. `false` when the lane
    /// cannot take it.
    pub(super) fn reread_automations(&mut self) -> bool {
        self.automation_job(AutomationJob::unasked(|_, _, _| Ok(()))).is_ok()
    }

    /// [`Self::automation_job`] for a change that needs the engine. One that has to start is waited
    /// for first; when it does not, the change is never made and nothing is recorded.
    pub(super) fn automation_engine_job(&mut self, job: AutomationJob, ask: EngineAsk) -> Result<(), HostError> {
        self.sync_automation_context();
        if matches!(ask, EngineAsk::Start(..)) {
            // One that read the services of the user before they changed goes once it has no work.
            self.retire_outdated_engine();
        }
        let asked = self.server.engine().cloned().and_then(|engine| ask.demand(&engine).map(|demand| (engine, demand)));
        match asked {
            Some((engine, demand)) => {
                let step = Box::new(move || EngineStep::ask(engine, demand));
                Ok(self.submit(AutomationScope::engine_step(job, step))?)
            }
            None => self.automation_job(job),
        }
    }

    /// Hands the current start-admissibility facts into `codepuppy-automation` using `settings`.
    /// On a frame (`on_frame == true`), never reads `self.settings` again and never probes the engine activator.
    fn sync_automation_context_with(&self, settings: &SettingsSnapshot, on_frame: bool) {
        let saved = saved_default(settings);
        let default_model = resolved_automation_model(&self.models, settings);
        let has_local_work = self.automation.view.service().is_some_and(AutomationService::has_local_work);
        let engine_takes_runs = if on_frame {
            self.automation.view.engine_takes_runs()
        } else if !has_local_work {
            true
        } else {
            self.server.engine().is_none_or(|engine| {
                let demand = EngineDemand::automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
                !engine.is_outdated_at_work(demand)
            })
        };
        let is_unread = self.account.is_sign_in_unreadable();
        let facts = StartFacts {
            // Whoever could not be read just now may be there in a moment.
            account_known: self.start.account_known() && !(is_unread && self.start.sign_in.may_sign_in_soon()),
            account: self.account.signed_in(),
            balance_known: self.account.service().is_none_or(|s| account_binding::facts(&s.snapshot()).verified),
            models_known: self.models.is_known() && !self.models.awaits_platform_list(),
            saved_default: saved,
            default_model,
            engine_takes_runs,
            ..StartFacts::default()
        };
        self.automation.view.sync_context(self.account.epoch(), is_unread, facts);
    }

    fn sync_automation_context(&self) {
        self.sync_automation_context_with(&self.settings.shared_snapshot(), false);
    }

    /// The model `codepuppy-models` resolves for a new plan or parsing question: an explicit saved default
    /// always counts; on `自动`, asks `codepuppy-models` so an account running on the user's own key never
    /// leaves `None` for an engine fallback to bill another payer.
    pub(super) fn automation_model(&self) -> Option<EngineModelRef> {
        resolved_automation_model(&self.models, &self.settings.shared_snapshot())
    }

    /// Starts a run of the automation `id` by hand.
    fn run_automation(&mut self, window: WindowId, id: AutomationId) -> Result<(), HostError> {
        // An unreadable ledger is no reason to start an engine.
        self.automation.view.readable()?;
        // Neither is a run that is refused anyway.
        let refused = self.automation.view.service().is_some_and(|service| service.refuses_to_run(&id));
        let (press, by) = (Press::Run(id.clone()), self.pressed_by(window));
        let job = AutomationJob::pressed(window, press, move |host, ids, clock| {
            host.run_now(&id, by.as_ref(), ids, clock).map(|_| ())
        });
        if refused {
            return self.automation_job(job);
        }
        let ask = EngineAsk::Start(ActivationPolicy::OnDemand, ActivationReason::UserAction);
        self.automation_engine_job(job, ask)
    }

    /// Opens the report of `run` in `window`. It is a message of the run's session, which this host does
    /// not follow: the first time it is read from the engine, and that changes nothing.
    fn open_run_report(&mut self, window: WindowId, run: &AutomationRunId) -> Result<(), HostError> {
        let report = self.automation.view.open_report(run)?;
        let record = self.automation.view.service().and_then(|service| service.run(run));
        let source = record.map(|record| (record.automation.clone(), record.staged.session_id.clone()));
        let in_a_message = matches!(report, PreviewResourceRef::RichBlock { .. });
        match (self.server.engine().cloned(), source) {
            (Some(engine), Some((automation, session))) if in_a_message && self.message_text(&report).is_none() => {
                let demand =
                    EngineAsk::AtWork(ActivationPolicy::OnDemand, ActivationReason::UserAction).demand(&engine);
                let asked = ReportAsked { window, automation, engine: Arc::clone(&engine), session, report };
                let step = Box::new(move || demand.map(|demand| EngineStep::ask(engine, demand)));
                Ok(self.submit(AutomationScope::report_step(asked, step))?)
            }
            _ => {
                self.own::<AutomationScope>().attach_report(window, &report);
                self.show_report(window, report)
            }
        }
    }

    /// Opens `report` in the preview pane of `window` and goes to the page that has the pane. A window
    /// that went elsewhere while the report was read stays there.
    fn show_report(&mut self, window: WindowId, report: PreviewResourceRef) -> Result<(), HostError> {
        self.show_preview(window, report)?;
        if self.windows.get(&window).is_some_and(|state| state.summary.surface == Surface::Automations) {
            self.switch_surface(window, Surface::Workspace);
        }
        Ok(())
    }

    /// What the automations have to do by themselves. What may not begin now stays due.
    fn poll_automations(&mut self, woke: bool) -> bool {
        self.keep_automations_current();
        self.sync_automation_context();
        if self.may_begin().is_err() {
            return false;
        }
        // Before the schedule, which gives up on a job that ended when nobody says how, and goes on to the next slot when
        // one is past.
        self.record_what_is_left();
        (self.automation.unrecorded.is_empty() && self.poll_schedule(woke))
            | self.follow_awaited_jobs()
            | self.follow_cloud_schedules()
            | self.follow_start_at_login()
            | self.follow_questions()
            | self.tell_when_to_wake()
            | self.tell_of_ended_runs()
    }

    /// Tells the user of the runs that ended, as far as their tasks want that. Returns whether it handed
    /// anything over.
    pub(super) fn tell_of_ended_runs(&mut self) -> bool {
        let (ended, locale) = (self.automation.view.take_ended(), self.kernel.locale);
        let mut is_told = false;
        for ended in ended.iter().filter(|ended| ended.notify) {
            let succeeded = matches!(ended.run.phase, RunPhase::Succeeded { .. });
            is_told |= self.tell_user(Alert::of_work(automation_binding::notice(ended, locale), succeeded));
        }
        is_told
    }

    /// What has the system start the application. Its jobs are those of the one process of the data root.
    pub(super) fn wakes(&self) -> Option<ScheduledWakes> {
        self.automation.wakes.clone().filter(|_| self.kernel.instance.is_some())
    }

    /// Tells the system when the application has to be there, when that changed.
    pub(super) fn tell_when_to_wake(&mut self) -> bool {
        let Some(wakes) = self.wakes() else { return false };
        let Some(turn) = self.automation.view.take_wakes() else { return false };
        let work = move || -> Settle<AutomationScope> {
            turn.answered(wakes.register(&turn.plan));
            Box::new(|_, _, _| None)
        };
        self.submit(Job::on(LaneName::Automation, work).within(&[])).is_ok()
    }

    /// Hands the next turn of the schedule to the background, when there is something to do.
    fn poll_schedule(&mut self, woke: bool) -> bool {
        // What is due is the business of the one process of the data root.
        let Some(owner) = self.kernel.root_ownership() else { return false };
        let Some((turn, step)) = self.automation.view.take_turn(self.kernel.clock.as_ref(), woke) else {
            return false;
        };
        let at = self.kernel.clock.now_utc();
        match step {
            SchedulePollStep::ReadZone => {
                let mut look = AutomationJob::unasked(AutomationHost::read_zone);
                look.settled = Box::new(move |_, _, _| {
                    drop(turn);
                    None
                });
                return self.automation_job(look).is_ok();
            }
            SchedulePollStep::AwaitAccount { record_not_started } => {
                if record_not_started {
                    self.record_unstarted(at, RunFailureReason::NotStarted);
                }
                return self.look_who_is_signed_in();
            }
            SchedulePollStep::AwaitBalance { record_not_started, refresh_balance } => {
                if record_not_started {
                    self.record_unstarted(at, RunFailureReason::NotStarted);
                }
                return if refresh_balance && !self.is_reading_account_status() {
                    self.look_at_account();
                    true
                } else {
                    false
                };
            }
            SchedulePollStep::AwaitModels { record_not_started } => {
                if record_not_started {
                    self.record_unstarted(at, RunFailureReason::NotStarted);
                }
                return self.look_which_models_there_are();
            }
            SchedulePollStep::RunLedger | SchedulePollStep::LookUpRuns | SchedulePollStep::StartDueRuns => {}
        }
        let starts = step == SchedulePollStep::StartDueRuns;
        let tracked = self.cloud.host().read().map(|jobs| jobs.not_back());
        let (abandoned, _) = self
            .automation
            .view
            .service()
            .map(|s| s.partition_awaited_cloud_jobs(tracked.as_deref(), None))
            .unwrap_or_default();
        let change = move |host: &mut AutomationHost, ids: &dyn IdMintPort, clock: &dyn ClockPort| {
            host.run_schedule(&owner, &abandoned, ids, clock)
        };
        let settled = move |own: &mut Own<'_, AutomationScope>, effects: &mut Effects, result| {
            if let Err(error) = result {
                turn.failed(own.clock.monotonic());
                let records = match &error {
                    AutomationError::Domain(err) => AutomationService::should_record_unstarted_error(err),
                    AutomationError::EngineOffline | AutomationError::LedgerUnreadable(_) => true,
                };
                if starts && records {
                    effects.look_again(AutomationEffect::NotStarted(at, unstarted_because(&error)));
                }
                // Nobody pressed anything, so every window that shows the automations says why none runs.
                effects.settle(HostEffect::TellPage {
                    surface: Surface::Automations,
                    error: AutomationError::into(error),
                });
            }
            None
        };
        let job = AutomationJob { window: None, press: None, change: Box::new(change), settled: Box::new(settled) };
        let queued = match step {
            SchedulePollStep::RunLedger => self.automation_job(job),
            SchedulePollStep::LookUpRuns => self
                .automation_engine_job(job, EngineAsk::AtWork(ActivationPolicy::OnEvent, ActivationReason::Recovery)),
            SchedulePollStep::StartDueRuns => {
                let ask = EngineAsk::Start(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
                self.automation_engine_job(job, ask)
            }
            SchedulePollStep::ReadZone
            | SchedulePollStep::AwaitAccount { .. }
            | SchedulePollStep::AwaitBalance { .. }
            | SchedulePollStep::AwaitModels { .. } => unreachable!(),
        };
        queued.is_ok()
    }

    /// Has the ledger say that what was due at `at` got no engine, for whoever looks at it later.
    fn record_unstarted(&mut self, at: UtcTimestamp, reason: RunFailureReason) {
        self.automation.unrecorded.unstarted.push((at, reason));
        self.record_what_is_left();
    }

    /// Queues the restore of the stored sign-in, which a start without a window leaves alone until
    /// something needs it. Returns whether it did.
    pub(super) fn look_who_is_signed_in(&mut self) -> bool {
        self.start.sign_in.is_due(self.kernel.clock.monotonic()) && self.restore_account().is_ok()
    }

    /// Asks the cloud about the jobs unfinished runs wait for, away from the frame, so a run ends when
    /// its last job has, whether or not anybody looks. Returns whether it handed anything over.
    fn follow_awaited_jobs(&mut self) -> bool {
        let tracked = self.cloud.host().read().map(|jobs| jobs.not_back());
        let account = self.cloud_account();
        let (_, awaited) = self
            .automation
            .view
            .service()
            .map(|s| s.partition_awaited_cloud_jobs(tracked.as_deref(), account.as_ref()))
            .unwrap_or_default();
        if awaited.is_empty() {
            return false;
        }
        if !self.start.account_known() {
            // The cloud knows the jobs by the account; its runs are read once that is known.
            return self.look_who_is_signed_in();
        }
        // Without the runs or a connection there is nobody to ask, and asking later costs nothing.
        let Ok(desk) = self.cloud_desk() else { return false };
        let Some(turn) = self.automation.view.take_cloud_turn(self.kernel.clock.as_ref()) else { return false };
        let ask = move |desk: &CloudDesk| {
            let (_, heard) = desk.follow_jobs(&awaited);
            drop(turn);
            heard
        };
        self.submit_cloud(None, desk, ask, |_: &mut Own<'_, AutomationScope>, effects, heard| {
            effects.look_again(AutomationEffect::JobsHeard(heard));
            None
        })
        .is_ok()
    }

    /// Records how far the cloud said these jobs are, for the runs that started them.
    fn cloud_jobs_heard(&mut self, heard: Vec<JobStatus>) {
        self.automation.unrecorded.heard.extend(heard);
        self.record_what_is_left();
    }

    /// Has the ledger say what is [left](Unrecorded). What the lane does not take is due at the next look.
    fn record_what_is_left(&mut self) {
        let left = std::mem::take(&mut self.automation.unrecorded);
        if left.is_empty() {
            return;
        }
        let Unrecorded { heard, unstarted } = left.clone();
        // What could not be written stays part of the state and is written with the next change.
        let job = AutomationJob::unasked(move |host, ids, clock| {
            let mut done = Ok(());
            for (at, reason) in unstarted {
                done = done.and(host.record_unstarted(at, reason, ids, clock));
            }
            for status in &heard {
                done = done.and(host.record_cloud_progress(&linked(status), ids, clock));
            }
            done
        });
        if self.automation_job(job).is_err() {
            self.automation.unrecorded = left;
        }
    }

    /// The page of the automations in the window of `state` under `settings`.
    pub(super) fn automation_props(
        &self,
        state: &WindowState,
        settings: &SettingsSnapshot,
    ) -> feature_automation::ViewProps {
        let model = resolved_automation_model(&self.models, settings);
        self.shown_automations(state, settings, model, automation_binding::props)
    }

    /// The automations as the sidebar of `state` lists them under `settings`.
    pub(super) fn automation_side(&self, state: &WindowState, settings: &SettingsSnapshot) -> SideView {
        self.shown_automations(state, settings, None, automation_binding::side)
    }

    /// What `word` makes of the automations as the window of `state` shows them, when new chats have `model`.
    fn shown_automations<T>(
        &self,
        state: &WindowState,
        settings: &SettingsSnapshot,
        model: Option<EngineModelRef>,
        word: impl Fn(&automation_binding::Shown<'_>) -> T,
    ) -> T {
        self.sync_automation_context_with(settings, true);
        let (tracked, account) = (self.cloud.host().read().map(|jobs| jobs.not_back()), self.cloud_account());
        word(&automation_binding::Shown {
            view: &self.automation.view,
            part: state.parts.automation(),
            folder: state.chat.as_ref().map(|chat| &chat.directory),
            followed: &|job| AutomationService::is_cloud_job_followed(tracked.as_deref(), job, account.as_ref()),
            account: self.account.signed_in(),
            model,
            login: self.automation.login.as_ref().and_then(LoginSwitch::shown),
            now: self.kernel.clock.now_utc(),
            instant: self.kernel.clock.monotonic(),
            locale: state.summary.locale,
        })
    }
}

fn resolved_automation_model(models: &ModelsScope, settings: &SettingsSnapshot) -> Option<EngineModelRef> {
    let saved = saved_default(settings);
    let resolved = models.resolved_for(&ChatChoice { saved: Some(saved), ..ChatChoice::default() });
    resolved.chat_model().map(ModelKey::engine_ref)
}

/// What a run that `error` kept from starting is on record with.
const fn unstarted_because(error: &AutomationError) -> RunFailureReason {
    match error {
        AutomationError::Domain(_) => RunFailureReason::NotReady,
        AutomationError::EngineOffline | AutomationError::LedgerUnreadable(_) => RunFailureReason::NotStarted,
    }
}

impl DesktopHost {
    /// How many automations failed when they last ran, for the narrow bar.
    pub(crate) fn failed_automations(&self) -> usize {
        self.core.borrow().automation.view.summary().map_or(0, |summary| summary.failed)
    }

    /// A press on the automations page.
    pub fn automation_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            // What was typed is no part of a press: it counts as it is now.
            let drawn = state.pressed(|drawn| drawn.page.as_ref()?.automations());
            drawn.map_or_else(
                || {
                    let settings = core.settings.shared_snapshot();
                    feature_automation::intent_action(&core.automation_props(state, &settings), intent)
                },
                |drawn| feature_automation::intent_action(drawn, intent),
            )
        };
        match action {
            Some(action) if self.accepts(window, action.depends_on()) => self.automation_action(window, action),
            _ => Ok(()),
        }
    }

    /// Forwards an automations page action to the automation domain. A change is written to the
    /// run ledger on the background worker, so the press never waits for the disk or the engine; its
    /// failure shows on the page. A run's report opens read-only in the window's preview pane;
    /// reopening it never runs anything again.
    pub fn automation_action(&self, window: WindowId, action: AutomationAction) -> Result<(), HostError> {
        let press = Press::of(&action);
        let mut core = self.core.borrow_mut();
        core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        if let Some(press) = &press
            && !core.own::<AutomationScope>().begins(window, press)?
        {
            return Ok(());
        }
        core.kernel.redraw();
        let mut begun = Ok(());
        match action {
            AutomationAction::Filter(filter) => {
                core.own::<AutomationScope>().on_page(window, |part| part.filter = filter);
            }
            AutomationAction::StartNew => core.own::<AutomationScope>().on_page(window, |part| {
                part.new_task();
            }),
            AutomationAction::CancelNew => core.leave_new_automation(window),
            AutomationAction::UseTemplate(index) => {
                let locale = core.windows.get(&window).map(|state| state.summary.locale).unwrap_or_default();
                if let Some(template) = automation_binding::templates(locale).nth(index) {
                    core.own::<AutomationScope>().type_automation(
                        window,
                        feature_automation::TextInput::Sentence,
                        template.sentence,
                    );
                }
            }
            AutomationAction::ShowTab(id, tab) => {
                core.own::<AutomationScope>().on_shown_page(window, &id, |page| page.tab = tab);
            }
            AutomationAction::ShowAllRuns(id) => {
                core.own::<AutomationScope>().on_shown_page(window, &id, |page| page.shows_all = true);
            }
            AutomationAction::Create => begun = core.make_automation(window),
            AutomationAction::AskModel => begun = core.ask_model_when(window),
            AutomationAction::Set { id, setting } => begun = core.set_automation(window, id, setting),
            AutomationAction::SaveName(id) => begun = core.save_automation_text(window, id, Row::Name),
            AutomationAction::SavePrompt(id) => begun = core.save_automation_text(window, id, Row::Prompt),
            AutomationAction::SaveAgain { id, row } => begun = core.save_automation_again(window, id, row),
            AutomationAction::SetEnabled { id, enabled } => {
                begun = core.turn_automation(window, id, enabled);
            }
            AutomationAction::RunNow(id) => {
                begun = core.run_again(window, id);
            }
            AutomationAction::CancelRun(run) => {
                let press = Press::Stop(run.clone());
                begun = core.automation_job(AutomationJob::pressed(window, press, move |host, ids, clock| {
                    host.stop(&run, ids, clock).map(|_| ())
                }));
            }
            AutomationAction::ShowResult(RunRef::Here(run)) => begun = core.open_run(window, run),
            AutomationAction::CloseRun => core.own::<AutomationScope>().close_run(window),
            AutomationAction::LookAtRun(run) => begun = core.look_at_run(window, run),
            AutomationAction::ReadRun(run) => begun = core.read_run_again(window, &run),
            AutomationAction::ShowReport(run) => begun = core.open_run_report(window, &run),
            AutomationAction::OpenRunFile { run, path } => begun = core.open_run_file(window, &run, path),
            AutomationAction::CopyRun(run) => core.copy_run(window, &run),
            AutomationAction::ShowResult(RunRef::InCloud(job)) => begun = core.open_cloud_files(window, &job),
            AutomationAction::FetchFiles(job) => begun = core.fetch_cloud_files(&job),
            AutomationAction::OpenRunChat(run) => begun = core.open_run_chat(window, &run),
            AutomationAction::Delete(id) => {
                begun = core.remove_automation(window, id);
            }
            AutomationAction::SignIn => {
                drop(core);
                return self.run_command(window, codepuppy_ui::Command::AccountSignIn);
            }
        }
        match press {
            Some(press) => core.own::<AutomationScope>().has_begun(window, &press, begun),
            None => begun,
        }
    }

    /// Adds or replaces an automation.
    pub fn upsert_automation(&self, task: codepuppy_automation::AutomationTask) -> Result<(), HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.upsert(task, ids, clock))?)
    }

    /// Runs the schedule: starts every due slot and looks up the runs that have not ended and the cloud
    /// jobs they wait for, in the background. It waits for nothing and needs no window, so whatever
    /// keeps the application going calls it next to [`Self::poll_background`], which takes in what
    /// became of it. However often it is called, a slot starts one run. Returns whether it handed
    /// anything to the background.
    pub fn poll_automation_schedule(&self) -> bool {
        self.core.borrow_mut().poll_automations(false)
    }

    /// Has the system start the application when something is due while it is closed.
    pub fn wake_by(&self, wakes: ScheduledWakes) {
        self.core.borrow_mut().automation.wakes = Some(wakes);
    }

    /// The machine woke up: [`Self::poll_automation_schedule`], without the pause it otherwise makes
    /// between two looks at a run or after an engine that did not start.
    pub fn on_system_wake(&self) -> bool {
        self.core.borrow_mut().poll_automations(true)
    }

    /// The cloud reported `report` about a job that the engine session `session` started: accepted,
    /// how far it is, or how it ended. When that session is an automation run's, the run's page shows
    /// it and the run does not count as done before the job has ended. Any other session's job
    /// changes nothing here.
    pub fn automation_cloud_job(&self, session: &SessionId, report: LinkedCloudJob) -> Result<(), HostError> {
        let session = session.clone();
        // What could not be written stays part of the state and is written with the next change.
        let job = AutomationJob::unasked(move |host, ids, clock| host.record_cloud_job(&session, report, ids, clock));
        self.core.borrow_mut().automation_job(job)
    }

    /// Starts every due automation slot and waits for it, so never from a frame. A host that is not the one
    /// of its data root starts none.
    pub fn tick_automations(&self) -> Result<usize, HostError> {
        let mut core = self.core.borrow_mut();
        core.finish_jobs();
        let Some(owner) = core.kernel.root_ownership() else { return Ok(0) };
        let needs_engine = core.server.engine().cloned().filter(|engine| {
            let ask = EngineAsk::Start(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
            let ready = ask.demand(engine).is_none() && core.models.is_known();
            let account = core.account.signed_in();
            core.automation.view.service().is_some_and(|service| {
                service.needs_engine_for_sync_tick(
                    core.kernel.clock.as_ref(),
                    core.automation.view.zone(),
                    account.as_ref(),
                    ready,
                )
            })
        });
        let held = match needs_engine {
            Some(engine) => {
                let demand = EngineDemand::automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
                let held = engine
                    .request_blocking(LeaseOwner::Application, demand)
                    .map_err(|_| AutomationError::EngineOffline)?;
                core.engine_registered();
                Some(EngineHold::new(engine, held))
            }
            None => None,
        };
        let result = core.automation_inline(|host, ids, clock| host.tick(&owner, ids, clock));
        drop(held);
        Ok(result?)
    }

    /// Moves a run forward: a staged prompt is steered once the ledger says it is staged.
    pub fn advance_automation(&self, run: &AutomationRunId) -> Result<RunPhase, HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.advance(run, ids, clock))?)
    }

    /// The engine reported how a run's turn ended.
    pub fn settle_automation(
        &self,
        run: &AutomationRunId,
        outcome: codepuppy_automation::TurnOutcome,
    ) -> Result<RunPhase, HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.settle(run, outcome, ids, clock))?)
    }

    pub fn automation_snapshot(&self) -> Option<codepuppy_automation::Snapshot> {
        self.core.borrow().automation.view.snapshot()
    }

    /// Unfinished runs the start reconciled.
    pub fn automation_recovered(&self) -> Vec<codepuppy_automation::RecoveredRun> {
        self.core.borrow().automation.view.recovered().to_vec()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet, VecDeque};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex, OnceLock};
    use std::time::Instant;

    use codepuppy_automation::{
        AutomationEnginePort, AutomationStoragePort, AutomationTask, BeginOutcome, CatchUpPolicy, CloudJobState,
        CloudJobSteps, EndedRun, EngineRefusal, LocalZone, Question, RunPhase, RunRecord, ScheduleSpec, StageRequest,
        StagedProbe, TaskEdit, TurnOutcome,
    };
    use codepuppy_cloud::{
        CloudAnswer, CloudFailure, CloudRoute, CloudStoragePorts, CloudToolCall, CloudTransportPort,
        DirectCloudHttpRequest, FirstPartyCloudTool, ReconcileFinding,
    };
    use codepuppy_contracts::entities::{
        ApprovalRequestId, AutomationId, CloudJobId, MessageId, PreviewResourceRef, ServerOwner, TurnId, WorkspaceId,
    };
    use codepuppy_contracts::layout::{
        BuildChannel, CloudStateFile, DataRoot, DataRootLayout, EngineStorageRoots, LayoutKey,
    };
    use codepuppy_contracts::models::{EngineModelFacts, ModelId, ProviderId};
    use codepuppy_contracts::ports::{ManualClock, MonotonicInstant, SequentialIdMint};
    use codepuppy_contracts::primitives::AmbiguousCause;
    use codepuppy_contracts::session::{
        ElicitationResolution, PromptAdmission, PromptDelivery, PromptSubmissionSnapshot,
    };
    use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
    use codepuppy_contracts::system::SystemFailure;
    use codepuppy_engine::sidecar_wire::UnattendedSession;
    use codepuppy_engine::{
        EngineApproval, EngineElicitation, EngineLiveNotification, EngineReadError, FileRegistrationSource,
        UnattendedDelivery,
    };
    use codepuppy_models::catalog_wire::ProviderProtocol;
    use codepuppy_models::custom_providers::{CustomModelEntryV1, CustomProviderEntryV1};
    use codepuppy_models::{CatalogError, EngineModelsSnapshot};
    use codepuppy_platform::system::notifications::{NotificationPermission, NotificationTarget};
    use codepuppy_platform::system::scheduled_wake::{WakeTime, WakeTimes};
    use codepuppy_session::timeline::{EventSeq, TimelineEvent};
    use codepuppy_session::{HistorySnapshot, PromptReconcilePort, PromptTransportPort, ReconcileOutcome};
    use codepuppy_storage::FileMark;
    use codepuppy_ui::host::{Env, Ime, Key, KeyEvent, Mods, Runtime};
    use codepuppy_ui::system::{LoginItemPort, LoginItemState, PowerChange};

    use super::automation_wakes::tests::Jobs;
    use super::input::tests::system_ended;
    use super::login::tests::Entry;
    use super::notices::tests::Center;
    use super::startup::GIVES_UP_AFTER;
    use super::*;
    use crate::HostEnvironment;
    use crate::bindings::sidebar::{ALLOW_LOGIN_KEY, LOGIN_KEY, NEW_KEY, PAUSE_KEY, task_key};
    use crate::composition::StartOrder;
    use crate::composition::engine::{
        Aspect, DirectoryOpened, EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineLossWatcher,
        EngineRuntimePorts, EngineSite, EngineStart, LazyRegistration,
    };
    use crate::runtime::resource_registry::DataRootKey;
    use crate::runtime::{StartFailure, StopReport, lock_at_once};
    use codepuppy_automation::{
        CLOUD_JOB_POLL_EVERY as CLOUD_EVERY, SCHEDULE_FOLLOW_EVERY as FOLLOW_EVERY,
        SCHEDULE_RETRY_AFTER as RETRY_AFTER, ZONE_REFRESH_EVERY as ZONE_EVERY,
    };

    /// Something a case holds back until it says so.
    type Gate = Arc<(Mutex<bool>, Condvar)>;
    type HeldStage = Arc<Mutex<Option<(Gate, std::sync::mpsc::Receiver<()>)>>>;

    /// Holds back the next that comes to `held`. The first says that it is there, the second lets it go on.
    fn hold_next(held: &HeldStage) -> (Gate, std::sync::mpsc::Sender<()>) {
        let entered = Arc::new((Mutex::new(false), Condvar::new()));
        let (tx, rx) = std::sync::mpsc::channel();
        *held.lock().unwrap() = Some((Arc::clone(&entered), rx));
        (entered, tx)
    }

    fn is_held(held: Option<(Gate, std::sync::mpsc::Receiver<()>)>) {
        if let Some((entered, rx)) = held {
            *entered.0.lock().unwrap() = true;
            entered.1.notify_all();
            rx.recv_timeout(PATIENCE).expect("the case never let it go on");
        }
    }

    const HOUR: u32 = 3_600_000;
    const PATIENCE: Duration = Duration::from_secs(30);

    // ── what lies outside the host ──────────────────────────────────────────────────────────

    #[derive(Clone, Debug)]
    enum Item {
        Waiting,
        Running,
        Finished(TurnOutcome),
    }

    /// Something that goes wrong between the host and the engine, once.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Loss {
        /// The prompt never arrives and neither does an answer.
        Stage,
        /// The prompt is taken in; the answer is lost.
        StageReceipt,
        /// The turn starts; the answer is lost.
        SteerReceipt,
        /// The question is taken in; the answer is lost.
        Asked,
        /// The engine ends before the turn starts.
        EngineAtSteer,
        /// The user takes a folder back once the engine has confirmed which runs nobody attends.
        FolderOnceTold,
    }

    /// What the desktop's extension in the engine was told of the runs nobody attends.
    #[derive(Default)]
    struct Extension {
        /// What the engine that runs goes by; one that starts knows of nobody.
        known: Mutex<Vec<UnattendedSession>>,
        /// Every list it was handed, and whether it had to be confirmed.
        told: Mutex<Vec<(Vec<UnattendedSession>, bool)>>,
        /// What becomes of the next lists; the ones after them are confirmed.
        answers: Mutex<VecDeque<UnattendedDelivery>>,
    }

    impl Extension {
        fn known(&self) -> Vec<UnattendedSession> {
            self.known.lock().unwrap().clone()
        }

        fn told(&self) -> usize {
            self.told.lock().unwrap().len()
        }

        fn take(&self, sessions: Vec<UnattendedSession>, limit: Duration) -> UnattendedDelivery {
            self.told.lock().unwrap().push((sessions.clone(), !limit.is_zero()));
            let answer = self.answers.lock().unwrap().pop_front().unwrap_or(UnattendedDelivery::Acknowledged);
            if answer == UnattendedDelivery::Acknowledged {
                *self.known.lock().unwrap() = sessions;
            }
            answer
        }

        /// Whether it goes by `staged` as a prompt nobody attends.
        fn knows(&self, staged: &StagedPromptRef) -> bool {
            self.known().contains(&UnattendedSession {
                session_id: staged.session_id.as_str().to_owned(),
                agent: Some(String::from("build")),
                prompt_id: staged.message_id.as_str().to_owned(),
            })
        }
    }

    type Meanwhile = Box<dyn FnOnce() + Send>;

    /// The inbox of the engine. It outlives the desktop, as the engine's own store does.
    #[derive(Default)]
    struct Inbox {
        extension: Extension,
        /// The generation of the engine that runs.
        running: AtomicU64,
        /// The user takes a folder back, which [`Engines`] has not heard yet.
        takes_back: AtomicBool,
        /// What the user does as the first run is told to begin, which then arrives nowhere.
        as_it_begins: Mutex<Option<Meanwhile>>,
        /// What they do as a project is opened for a run or a question, after so many more of them.
        as_it_opens: Mutex<Option<(usize, Meanwhile)>>,
        /// It has confirmed which runs nobody attends, and the desktop has not counted that yet.
        hold_told: HeldStage,
        /// Prompts that were staged on an engine that did not know them as unattended.
        unannounced: AtomicUsize,
        /// Turns that started while the engine took them for attended: what they ask for would wait
        /// for a person until it runs out.
        attended: AtomicUsize,
        items: Mutex<BTreeMap<MessageId, Item>>,
        /// What it answers every run from now on.
        answer: Mutex<Option<String>>,
        /// What the runs were told to do, in the order they were staged.
        prompts: Mutex<Vec<String>>,
        /// The projects they were staged in.
        projects: Mutex<Vec<Option<CanonicalDirectory>>>,
        /// The models they were staged with.
        models: Mutex<Vec<Option<EngineModelRef>>>,
        /// The models parsing questions were asked with.
        asked_models: Mutex<Vec<Option<EngineModelRef>>>,
        /// Models reported by this engine's `RegistrationSource`.
        registered_models: Mutex<Vec<EngineModelRef>>,
        /// Session histories for reading engine-side run reports.
        histories: Mutex<BTreeMap<SessionId, HistorySnapshot>>,
        loss: Mutex<Option<Loss>>,
        /// Lookups still to go unanswered.
        unreachable: AtomicUsize,
        /// Transient `report_text` read failures after `probe` already saw `Completed`.
        fail_report_reads: AtomicUsize,
        stages: AtomicUsize,
        steers: AtomicUsize,
        /// The engine each run was handed to, and the one it was then told to begin on.
        went_to: Mutex<Vec<u64>>,
        probes: AtomicUsize,
        /// What the desktop itself asked, and what of that was stopped.
        asked: Mutex<Vec<StagedPromptRef>>,
        cancelled: Mutex<Vec<StagedPromptRef>>,
        /// The sessions that were taken away.
        removed: Mutex<Vec<StagedPromptRef>>,
        /// Turns that started.
        executions: AtomicUsize,
        /// What the engine says by itself, and the requests it waits for an answer to.
        says: Mutex<VecDeque<EngineLiveNotification>>,
        asks: Mutex<Vec<EngineApproval>>,
        /// The subagents, each with the session it works for.
        works_for: Mutex<BTreeMap<SessionId, SessionId>>,
        /// The folders opened in the fence, and how many prompts were staged before each.
        opened: Mutex<Vec<(String, usize)>>,
        /// What becomes of the next of them; the ones after are open.
        fence: Mutex<VecDeque<DirectoryOpened>>,
        /// The questions that wait, each with the folder it is asked in, and those that were taken back.
        questions: Mutex<Vec<(CanonicalDirectory, EngineElicitation)>>,
        taken_back: Mutex<Vec<String>>,
    }

    impl Inbox {
        /// The tool call of `session` asks for `request`.
        fn ask(&self, host: &DesktopHost, session: &SessionId, request: &str) {
            let core = host.core.borrow();
            let asked = EngineApproval {
                request: ApprovalRequestId::new(request).unwrap(),
                session: session.clone(),
                fence: core.fence(),
                directory: Ok(core.workspace.snapshot().open[0].directory.clone()),
                action: String::from("bash"),
                resources: vec![String::from("git push")],
                save: vec![String::from("git push")],
                source: None,
                metadata: serde_json::Value::Null,
                message: None,
            };
            self.asks.lock().unwrap().push(asked.clone());
            self.says.lock().unwrap().push_back(EngineLiveNotification::ApprovalAsked(asked));
        }

        /// The turn of `session` starts, as the event stream says it.
        fn starts_turn(&self, session: &SessionId) {
            let generation = EngineGeneration::new(self.running.load(Ordering::SeqCst));
            let event = TimelineEvent::ExecutionStarted { turn_id: None };
            self.says.lock().unwrap().push_back(EngineLiveNotification::SessionEvent {
                session: session.clone(),
                directory: Ok(CanonicalDirectory::new("/work/reports").unwrap()),
                event: LiveEvent { generation, seq: EventSeq::new(1), event },
            });
        }

        /// Loses what `loss` says, and with it the lookups that follow until the desktop is gone.
        fn lose(&self, loss: Loss) {
            *self.loss.lock().unwrap() = Some(loss);
        }

        /// Whether `loss` is what goes wrong next. It is over then.
        fn is_next(&self, loss: Loss) -> bool {
            self.loss.lock().unwrap().take_if(|next| *next == loss).is_some()
        }

        fn lost(&self, loss: Loss) -> bool {
            let lost = self.is_next(loss);
            if lost {
                self.unreachable.store(1, Ordering::SeqCst);
            }
            lost
        }

        fn say(&self, answer: &str) {
            *self.answer.lock().unwrap() = Some(answer.to_owned());
        }

        fn finish(&self, run: &RunRecord, outcome: TurnOutcome) {
            self.items.lock().unwrap().insert(run.staged.message_id.clone(), Item::Finished(outcome));
        }

        /// `(stages, steers, turns that started)` so far, none of which waits for a person.
        fn counts(&self) -> (usize, usize, usize) {
            let count = |counter: &AtomicUsize| counter.load(Ordering::SeqCst);
            assert_eq!(count(&self.attended), 0, "a turn started before the engine knew that nobody attends it");
            assert_eq!(
                count(&self.unannounced),
                0,
                "a prompt was staged before the engine knew that nobody attends it"
            );
            (count(&self.stages), count(&self.steers), count(&self.executions))
        }
    }

    fn unanswered() -> MutationFailure<EngineRefusal> {
        MutationFailure::Ambiguous { correlation_id: String::from("inbox"), cause: AmbiguousCause::Timeout }
    }

    impl AutomationEnginePort for Inbox {
        fn stage(&self, request: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
            self.stages.fetch_add(1, Ordering::SeqCst);
            assert_eq!((request.delivery, request.resume), (PromptDelivery::Queue, false), "staging starts nothing");
            if self.lost(Loss::Stage) {
                return Err(unanswered());
            }
            if !self.extension.knows(&request.staged) {
                self.unannounced.fetch_add(1, Ordering::SeqCst);
            }
            self.prompts.lock().unwrap().push(request.prompt.clone());
            self.projects.lock().unwrap().push(request.workspace_directory.clone());
            self.models.lock().unwrap().push(request.model.clone());
            self.items.lock().unwrap().insert(request.staged.message_id.clone(), Item::Waiting);
            if self.lost(Loss::StageReceipt) { Err(unanswered()) } else { Ok(()) }
        }

        fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            self.steers.fetch_add(1, Ordering::SeqCst);
            if let Some(meanwhile) = self.as_it_begins.lock().unwrap().take() {
                meanwhile();
                return Err(unanswered());
            }
            let mut items = self.items.lock().unwrap();
            let item = items.get_mut(&staged.message_id).expect("only a staged prompt is steered");
            if matches!(item, Item::Waiting) {
                *item = Item::Running;
                self.executions.fetch_add(1, Ordering::SeqCst);
                if !self.extension.knows(staged) {
                    self.attended.fetch_add(1, Ordering::SeqCst);
                }
            }
            if self.lost(Loss::SteerReceipt) { Err(unanswered()) } else { Ok(()) }
        }

        fn ask(&self, question: &Question) -> Result<(), MutationFailure<EngineRefusal>> {
            if !self.extension.knows(&question.staged) {
                self.unannounced.fetch_add(1, Ordering::SeqCst);
            }
            self.prompts.lock().unwrap().push(question.text.clone());
            self.projects.lock().unwrap().push(question.workspace_directory.clone());
            self.asked_models.lock().unwrap().push(question.model.clone());
            self.asked.lock().unwrap().push(question.staged.clone());
            self.items.lock().unwrap().insert(question.staged.message_id.clone(), Item::Running);
            self.executions.fetch_add(1, Ordering::SeqCst);
            if self.lost(Loss::Asked) { Err(unanswered()) } else { Ok(()) }
        }

        fn remove(&self, staged: &StagedPromptRef) -> bool {
            assert!(self.extension.knows(staged), "it was taken for a chat before it was gone");
            self.items.lock().unwrap().remove(&staged.message_id);
            self.removed.lock().unwrap().push(staged.clone());
            true
        }

        fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            if self.unreachable.load(Ordering::SeqCst) > 0 {
                return Err(unanswered());
            }
            if let Some(item) = self.items.lock().unwrap().get_mut(&staged.message_id) {
                *item = Item::Finished(TurnOutcome::Cancelled);
            }
            self.cancelled.lock().unwrap().push(staged.clone());
            Ok(())
        }

        fn probe(&self, staged: &StagedPromptRef) -> StagedProbe {
            self.probes.fetch_add(1, Ordering::SeqCst);
            if self.unreachable.load(Ordering::SeqCst) > 0 {
                return StagedProbe::Unreachable { cause: AmbiguousCause::Timeout };
            }
            let turn = TurnId::new(format!("turn_{}", staged.message_id.as_str())).unwrap();
            match self.items.lock().unwrap().get(&staged.message_id).cloned() {
                None => StagedProbe::Absent,
                Some(Item::Waiting) => StagedProbe::Pending { delivery: PromptDelivery::Queue },
                Some(Item::Running) => StagedProbe::Running { turn },
                Some(Item::Finished(outcome)) => StagedProbe::Finished { turn, outcome },
            }
        }
    }

    /// One engine. What it is asked reaches the inbox only while it is the one that runs.
    #[derive(Clone)]
    struct Running {
        inbox: Arc<Inbox>,
        generation: EngineGeneration,
        watcher: Arc<dyn EngineLossWatcher>,
    }

    impl Running {
        /// The inbox, unless this engine ended or ends now because of `loss`.
        fn inbox(&self, loss: Option<Loss>) -> Result<&Inbox, MutationFailure<EngineRefusal>> {
            if loss.is_some_and(|loss| self.inbox.is_next(loss)) {
                self.end();
            }
            let runs = self.inbox.running.load(Ordering::SeqCst) == self.generation.get();
            if runs { Ok(&self.inbox) } else { Err(unanswered()) }
        }

        /// It ends by itself.
        fn end(&self) {
            self.inbox.running.store(0, Ordering::SeqCst);
            self.watcher.engine_lost(self.generation);
        }
    }

    impl AutomationEnginePort for Running {
        fn stage(&self, request: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
            let inbox = self.inbox(None)?;
            inbox.went_to.lock().unwrap().push(self.generation.get());
            inbox.stage(request)
        }

        fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            let inbox = self.inbox(Some(Loss::EngineAtSteer))?;
            inbox.went_to.lock().unwrap().push(self.generation.get());
            inbox.steer(staged)
        }

        fn ask(&self, question: &Question) -> Result<(), MutationFailure<EngineRefusal>> {
            let inbox = self.inbox(None)?;
            inbox.went_to.lock().unwrap().push(self.generation.get());
            AutomationEnginePort::ask(inbox, question)
        }

        fn remove(&self, staged: &StagedPromptRef) -> bool {
            self.inbox(None).is_ok_and(|inbox| inbox.remove(staged))
        }

        fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            self.inbox(None)?.cancel(staged)
        }

        fn probe(&self, staged: &StagedPromptRef) -> StagedProbe {
            let gone = StagedProbe::Unreachable { cause: AmbiguousCause::Transport };
            self.inbox(None).map_or(gone, |inbox| inbox.probe(staged))
        }

        fn report_text(&self, _: &StagedPromptRef, _: &PreviewResourceRef) -> Result<Option<String>, AmbiguousCause> {
            let inbox = self.inbox(None).map_err(|_| AmbiguousCause::Transport)?;
            if inbox.fail_report_reads.load(Ordering::SeqCst) > 0 {
                inbox.fail_report_reads.fetch_sub(1, Ordering::SeqCst);
                return Err(AmbiguousCause::Transport);
            }
            Ok(inbox.answer.lock().unwrap().clone())
        }
    }

    /// What the engine is to the conversations. A run touches none of it but the extension.
    struct Chat(Running);

    impl PromptTransportPort for Chat {
        fn submit(&self, _: &PromptSubmissionSnapshot) -> PromptAdmission {
            panic!("an automation sends no chat prompt")
        }
    }

    impl PromptReconcilePort for Chat {
        fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
            panic!("an automation looks up no chat prompt")
        }
    }

    impl EngineControlPort for Chat {
        fn control(&self, _: &EngineControl) -> Result<(), ControlFailure> {
            panic!("an automation controls no chat turn")
        }

        fn settle_elicitation(&self, reply: &codepuppy_session::ElicitationReply) -> Result<(), ControlFailure> {
            assert!(matches!(reply.resolution, ElicitationResolution::Cancelled { .. }), "nobody answers for a run");
            self.0.inbox.questions.lock().unwrap().retain(|(_, asked)| asked.prompt.id != reply.id);
            self.0.inbox.taken_back.lock().unwrap().push(reply.id.to_string());
            Ok(())
        }
    }

    impl ApprovalReplyPort for Chat {
        fn reply_once(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            panic!("an automation answers no approval")
        }

        fn reply_reject(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            panic!("an automation answers no approval")
        }
    }

    impl RegistrationSource for Chat {
        fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
            let facts = EngineModelFacts::Ready(self.0.inbox.registered_models.lock().unwrap().clone());
            Ok(EngineModelsSnapshot { generation: self.0.generation, facts })
        }
    }

    impl EngineLivePort for Chat {
        fn next_notification(&self) -> Option<EngineLiveNotification> {
            self.0.inbox.says.lock().unwrap().pop_front()
        }

        fn history(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
            self.0.inbox.histories.lock().unwrap().get(session).cloned().ok_or(EngineReadError::SessionNotFound)
        }

        fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
            let asks = self.0.inbox.asks.lock().unwrap();
            Ok(asks.iter().filter(|asked| &asked.session == session).cloned().collect())
        }

        fn lineage(&self, session: &SessionId, _: &CanonicalDirectory) -> codepuppy_engine::Lineage {
            let works_for = self.0.inbox.works_for.lock().unwrap();
            let line = std::iter::successors(Some(session.clone()), |session| works_for.get(session).cloned());
            Ok(Some(line.collect()))
        }

        fn elicitations(&self, directory: &CanonicalDirectory) -> Result<Vec<EngineElicitation>, EngineReadError> {
            let questions = self.0.inbox.questions.lock().unwrap();
            Ok(questions.iter().filter(|(folder, _)| folder == directory).map(|(_, asked)| asked.clone()).collect())
        }

        fn open_directories(&self, directories: &[CanonicalDirectory], _: Duration) -> DirectoryOpened {
            let staged = self.0.inbox.stages.load(Ordering::SeqCst);
            let opened = directories.iter().map(|directory| (directory.as_str().to_owned(), staged));
            self.0.inbox.opened.lock().unwrap().extend(opened);
            let mut later = self.0.inbox.as_it_opens.lock().unwrap();
            match later.take() {
                Some((0, meanwhile)) => meanwhile(),
                Some((more, meanwhile)) => *later = Some((more - 1, meanwhile)),
                None => {}
            }
            drop(later);
            self.0.inbox.fence.lock().unwrap().pop_front().unwrap_or(DirectoryOpened::Opened)
        }

        fn extension_active(&self) -> bool {
            true
        }

        fn publish_unattended(&self, sessions: Vec<UnattendedSession>, limit: Duration) -> UnattendedDelivery {
            let Ok(inbox) = self.0.inbox(None) else { return UnattendedDelivery::NotDelivered };
            let answer = inbox.extension.take(sessions, limit);
            let held = inbox.hold_told.lock().unwrap().take();
            is_held(held);
            if inbox.is_next(Loss::FolderOnceTold) {
                inbox.takes_back.store(true, Ordering::SeqCst);
            }
            answer
        }
    }

    /// What starts engines: every start says what it is for and waits while starts are held.
    #[derive(Default)]
    struct Engines {
        inbox: Arc<Inbox>,
        state: Mutex<EnginesState>,
        changed: Condvar,
        /// The document of the user's services. Each of them marks as it starts what stands there, like the real one.
        services: OnceLock<PathBuf>,
    }

    #[derive(Default)]
    struct EnginesState {
        starts: Vec<EnginePurpose>,
        stops: usize,
        held: bool,
        fails: bool,
        /// No engine starts at all.
        offline: bool,
        /// How many had started when the user last took a folder back.
        taken_back_from: usize,
        /// How many had started when the user last replaced or removed a key.
        other_keys_from: usize,
        /// The mark of the user's services as each of them started.
        services: BTreeMap<EngineInstanceId, Option<FileMark>>,
        /// The engine that started last.
        latest: Option<Running>,
        /// How often it gave a sign of life. `None` for one that gives none.
        signs: Option<u64>,
        watcher: Option<Arc<dyn EngineLossWatcher>>,
    }

    impl Engines {
        fn services(&self) -> Option<FileMark> {
            self.services.get().map(|document| FileMark::of(document))
        }

        /// The engine that runs ends by itself.
        fn crash(&self) {
            self.state.lock().unwrap().latest.as_ref().unwrap().end();
        }

        fn hold(&self, held: bool) {
            self.state.lock().unwrap().held = held;
            self.changed.notify_all();
        }

        /// The user replaces or removes a key, which an engine reads as it starts.
        fn keys_changed(&self) {
            let mut state = self.state.lock().unwrap();
            state.other_keys_from = state.starts.len();
        }

        /// The next start fails.
        fn fail_next(&self) {
            self.state.lock().unwrap().fails = true;
        }

        fn go_offline(&self, offline: bool) {
            self.state.lock().unwrap().offline = offline;
        }

        fn starts(&self) -> Vec<EnginePurpose> {
            self.state.lock().unwrap().starts.clone()
        }

        fn stops(&self) -> usize {
            self.state.lock().unwrap().stops
        }
    }

    impl EngineActivatorPort for Engines {
        fn engine_owner(&self) -> ServerOwner {
            ServerOwner::Managed
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            let mut state = self.state.lock().unwrap();
            state.starts.push(start.purpose);
            let instance = EngineInstanceId(state.starts.len() as u64);
            let (mut state, waited) = self.changed.wait_timeout_while(state, PATIENCE, |state| state.held).unwrap();
            assert!(!waited.timed_out(), "the test never let the engine start");
            if std::mem::take(&mut state.fails) || state.offline {
                return Err(StartFailure::clean("engine-exited"));
            }
            let watcher = state.watcher.clone().unwrap();
            let running = Running { inbox: self.inbox.clone(), generation: start.generation, watcher };
            state.latest = Some(running.clone());
            state.services.insert(instance, self.services());
            self.inbox.extension.known.lock().unwrap().clear();
            self.inbox.running.store(start.generation.get(), Ordering::SeqCst);
            let chat = Arc::new(Chat(running.clone()));
            Ok(EngineRuntimePorts {
                instance,
                generation: start.generation,
                prompts: chat.clone(),
                control: chat.clone(),
                approvals: chat.clone(),
                registration: chat.clone(),
                automation: Arc::new(running),
                live: chat,
            })
        }

        fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
            self.state.lock().unwrap().stops += 1;
            StopReport::Released
        }

        fn disconnect_engine(&self, _: EngineInstanceId) {}

        fn signs_of_life(&self, _: EngineInstanceId) -> Option<u64> {
            self.state.lock().unwrap().signs
        }

        fn watch_losses(&self, watcher: Arc<dyn EngineLossWatcher>) {
            self.state.lock().unwrap().watcher = Some(watcher);
        }

        fn folder_taken_back(&self) {
            let mut state = self.state.lock().unwrap();
            state.taken_back_from = state.starts.len();
        }

        fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
            match aspect {
                Aspect::Folders => {}
                Aspect::Account => return instance.0 <= self.state.lock().unwrap().other_keys_from as u64,
                Aspect::Files => {
                    let state = self.state.lock().unwrap();
                    return state.services.get(&instance).is_some_and(|read| *read != self.services());
                }
                Aspect::Packages | Aspect::Projects => return false,
            }
            if self.inbox.takes_back.swap(false, Ordering::SeqCst) {
                self.folder_taken_back();
            }
            instance.0 <= self.state.lock().unwrap().taken_back_from as u64
        }
    }

    /// The cloud: accepts every job under the next scripted name, and says how far each one is.
    struct Cloud {
        names: Mutex<VecDeque<CloudJobId>>,
        /// `status` as the platform spells it; a job nobody moved is queued.
        phases: Mutex<BTreeMap<CloudJobId, &'static str>>,
        answers: Mutex<BTreeMap<CloudJobId, &'static str>>,
        /// How often it was asked how far a job is.
        asked: AtomicUsize,
        /// The jobs it was told to stop, each time.
        stopped: Mutex<Vec<CloudJobId>>,
        /// Balance (in fen) answered for `AccountStatus`; `None` simulates unreachable.
        account_status: Mutex<Option<i64>>,
        /// How often `AccountStatus` was requested.
        status_asked: AtomicUsize,
        /// Optional gate + scripted outcome for `ScheduleChange` (`PATCH /v1/cloud/schedules/:id`).
        schedule_change: Mutex<Option<ScheduleChangeGate>>,
        schedule_changes: AtomicUsize,
        schedule_change_ambiguous: AtomicBool,
        on_schedule_change: Mutex<Option<ScheduleChangeHook>>,
        schedule_makes: AtomicUsize,
        schedule_make_ambiguous: AtomicBool,
        schedule_make_refusal: Mutex<Option<CloudFailure>>,
        fail_next_schedules: AtomicUsize,
        schedule_deletes: AtomicUsize,
        schedules_override: Mutex<Option<Result<Vec<serde_json::Value>, bool>>>,
        fired_override: Mutex<Option<FiredOverride>>,
        on_schedule_make: Mutex<Option<Box<dyn Fn() + Send>>>,
        on_schedule_end: Mutex<Option<Box<dyn Fn() + Send>>>,
        schedule_end_gate: Mutex<Option<(Gate, Mutex<std::sync::mpsc::Receiver<()>>)>>,
        schedule_end_ambiguous: AtomicBool,
    }

    type FiredOverride = Result<Vec<(String, String, i64)>, bool>;
    type ScheduleChangeGate = (Gate, Mutex<std::sync::mpsc::Receiver<Result<(), CloudFailure>>>);
    type ScheduleChangeHook = Box<dyn Fn(&str, bool) + Send>;

    impl Default for Cloud {
        fn default() -> Self {
            Self {
                names: Mutex::default(),
                phases: Mutex::default(),
                answers: Mutex::default(),
                asked: AtomicUsize::new(0),
                stopped: Mutex::default(),
                account_status: Mutex::new(Some(100_000)),
                status_asked: AtomicUsize::new(0),
                schedule_change: Mutex::default(),
                schedule_changes: AtomicUsize::new(0),
                schedule_change_ambiguous: AtomicBool::new(false),
                on_schedule_change: Mutex::default(),
                schedule_makes: AtomicUsize::new(0),
                schedule_make_ambiguous: AtomicBool::new(false),
                schedule_make_refusal: Mutex::default(),
                fail_next_schedules: AtomicUsize::new(0),
                schedule_deletes: AtomicUsize::new(0),
                schedules_override: Mutex::default(),
                fired_override: Mutex::default(),
                on_schedule_make: Mutex::default(),
                on_schedule_end: Mutex::default(),
                schedule_end_gate: Mutex::default(),
                schedule_end_ambiguous: AtomicBool::new(false),
            }
        }
    }

    impl Cloud {
        fn accepts(&self, job: CloudJobId) {
            self.names.lock().unwrap().push_back(job);
        }

        fn moves(&self, job: CloudJobId, status: &'static str) {
            self.phases.lock().unwrap().insert(job, status);
        }

        fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }

        fn set_account_status(&self, balance_fen: Option<i64>) {
            *self.account_status.lock().unwrap() = balance_fen;
        }

        fn hold_next_schedule_change(&self) -> (Gate, std::sync::mpsc::Sender<Result<(), CloudFailure>>) {
            let entered = Arc::new((Mutex::new(false), Condvar::new()));
            let (tx, rx) = std::sync::mpsc::channel();
            *self.schedule_change.lock().unwrap() = Some((Arc::clone(&entered), Mutex::new(rx)));
            (entered, tx)
        }

        fn hold_next_schedule_end(&self) -> (Gate, std::sync::mpsc::Sender<()>) {
            let entered = Arc::new((Mutex::new(false), Condvar::new()));
            let (tx, rx) = std::sync::mpsc::channel();
            *self.schedule_end_gate.lock().unwrap() = Some((Arc::clone(&entered), Mutex::new(rx)));
            (entered, tx)
        }
    }

    impl CloudTransportPort for Cloud {
        fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
            match request.route() {
                CloudRoute::AccountStatus => {
                    self.status_asked.fetch_add(1, Ordering::SeqCst);
                    let Some(balance_fen) = *self.account_status.lock().unwrap() else {
                        return Err(MutationFailure::Ambiguous {
                            correlation_id: String::from("status"),
                            cause: AmbiguousCause::Transport,
                        });
                    };
                    let active = balance_fen >= 0;
                    let body = serde_json::json!({
                        "schema_version": 1,
                        "account": {
                            "suspended": false,
                            "plan": { "status": if active { "active" } else { "none" }, "tier": if active { "member" } else { "free" } },
                            "wallet": { "balance_fen": balance_fen, "available_fen": balance_fen },
                            "admission": { "ok": active },
                        }
                    });
                    Ok(CloudAnswer::Body(body.to_string().into_bytes()))
                }
                CloudRoute::JobDispatch => {
                    Ok(CloudAnswer::Accepted { job: self.names.lock().unwrap().pop_front().expect("a scripted job") })
                }
                CloudRoute::JobStatus => {
                    self.asked.fetch_add(1, Ordering::SeqCst);
                    let job = request.job().unwrap();
                    let status = self.phases.lock().unwrap().get(job).copied().unwrap_or("queued");
                    let result = self.answers.lock().unwrap().get(job).copied().map(|ans| {
                        serde_json::json!({
                            "kind": "research", "question": "q", "searchBackend": "native",
                            "subQuestions": ["q"], "finalAnswer": ans, "citations": [],
                        })
                    });
                    let body = serde_json::json!({
                        "schema_version": 1, "job_id": job.as_str(), "status": status, "autonomy": "pipeline",
                        "kind": "code-review", "progress": { "phase": status }, "artifact_ids": [], "result": result,
                        "error": null,
                    });
                    Ok(CloudAnswer::Body(body.to_string().into_bytes()))
                }
                CloudRoute::JobCancel => {
                    let job = request.job().unwrap();
                    self.stopped.lock().unwrap().push(job.clone());
                    self.moves(job.clone(), "cancelling");
                    let body = serde_json::json!({
                        "schema_version": 1, "job_id": job.as_str(), "status": "cancelling", "accepted": true,
                    });
                    Ok(CloudAnswer::Body(body.to_string().into_bytes()))
                }
                CloudRoute::Schedules => {
                    if self
                        .fail_next_schedules
                        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n > 0).then(|| n - 1))
                        .is_ok()
                    {
                        return Err(MutationFailure::Ambiguous {
                            correlation_id: String::from("schedules"),
                            cause: AmbiguousCause::Transport,
                        });
                    }
                    if let Some(scripted) = self.schedules_override.lock().unwrap().clone() {
                        return match scripted {
                            Ok(list) => {
                                Ok(CloudAnswer::Body(serde_json::json!({ "schedules": list }).to_string().into_bytes()))
                            }
                            Err(true) => Err(MutationFailure::definite(CloudFailure::Forbidden)),
                            Err(false) => Err(MutationFailure::Ambiguous {
                                correlation_id: String::from("schedules"),
                                cause: AmbiguousCause::Transport,
                            }),
                        };
                    }
                    let view = serde_json::json!({
                        "schedules": [{
                            "id": "sch_1", "name": "云端计划", "cron": "0 9 * * *", "tz": "Asia/Shanghai",
                            "envelope": { "schema_version": 1, "idempotency_key": "cp-cloud", "autonomy": "pipeline",
                                          "kind": "research", "input": { "question": "检查" } },
                            "enabled": true, "next_fire_at": 1_784_700_000_000_i64, "last_job_id": null,
                            "consecutive_failures": 0, "disabled_reason": null, "created_at": 1, "updated_at": 1,
                        }]
                    });
                    Ok(CloudAnswer::Body(view.to_string().into_bytes()))
                }
                CloudRoute::FiredJobs => {
                    let since = request
                        .query()
                        .iter()
                        .find_map(|(k, v)| (*k == "since").then(|| v.parse::<i64>().ok()).flatten())
                        .unwrap_or(0);
                    if let Some(scripted) = self.fired_override.lock().unwrap().clone() {
                        return match scripted {
                            Ok(list) => {
                                let jobs: Vec<_> = list
                                    .into_iter()
                                    .filter(|(_, _, at)| *at >= since)
                                    .map(|(sid, jid, at)| serde_json::json!({ "schedule_id": sid, "job_id": jid, "fired_at": at }))
                                    .collect();
                                Ok(CloudAnswer::Body(serde_json::json!({ "jobs": jobs }).to_string().into_bytes()))
                            }
                            Err(true) => Err(MutationFailure::definite(CloudFailure::Forbidden)),
                            Err(false) => Err(MutationFailure::Ambiguous {
                                correlation_id: String::from("fired"),
                                cause: AmbiguousCause::Transport,
                            }),
                        };
                    }
                    Ok(CloudAnswer::Body(br#"{"jobs":[]}"#.to_vec()))
                }
                CloudRoute::ScheduleMake => {
                    let n = self.schedule_makes.fetch_add(1, Ordering::SeqCst) + 1;
                    if let Some(hook) = self.on_schedule_make.lock().unwrap().as_ref() {
                        hook();
                    }
                    if let Some(failure) = self.schedule_make_refusal.lock().unwrap().take() {
                        return Err(MutationFailure::definite(failure));
                    }
                    let body: serde_json::Value = serde_json::from_slice(request.body()).unwrap_or_default();
                    let view = serde_json::json!({
                        "id": format!("sch_made_{n}"),
                        "name": body.get("name").cloned().unwrap_or_else(|| serde_json::json!("云端计划")),
                        "cron": body.get("cron").cloned().unwrap_or_else(|| serde_json::json!("0 9 * * *")),
                        "tz": body.get("tz").cloned().unwrap_or_else(|| serde_json::json!("UTC+08:00")),
                        "envelope": body.get("envelope").cloned().unwrap_or_default(),
                        "enabled": body.get("enabled").and_then(serde_json::Value::as_bool).unwrap_or(true),
                        "next_fire_at": 1_784_700_000_000_i64,
                        "last_job_id": null,
                        "consecutive_failures": 0,
                        "disabled_reason": null,
                        "created_at": 1,
                        "updated_at": 1,
                    });
                    if let Some(Ok(list)) = self.schedules_override.lock().unwrap().as_mut() {
                        list.push(view.clone());
                    }
                    if self.schedule_make_ambiguous.load(Ordering::SeqCst) {
                        return Err(MutationFailure::Ambiguous {
                            correlation_id: String::from("make"),
                            cause: AmbiguousCause::Transport,
                        });
                    }
                    Ok(CloudAnswer::Body(view.to_string().into_bytes()))
                }
                CloudRoute::ScheduleEnd => {
                    self.schedule_deletes.fetch_add(1, Ordering::SeqCst);
                    if self.schedule_end_ambiguous.load(Ordering::SeqCst) {
                        return Err(MutationFailure::Ambiguous {
                            correlation_id: String::from("end"),
                            cause: AmbiguousCause::Transport,
                        });
                    }
                    let id = request.schedule().unwrap().as_str().to_owned();
                    if let Some(hook) = self.on_schedule_end.lock().unwrap().as_ref() {
                        hook();
                    }
                    if let Some((entered, rx)) = self.schedule_end_gate.lock().unwrap().take() {
                        *entered.0.lock().unwrap() = true;
                        entered.1.notify_all();
                        rx.lock().unwrap().recv_timeout(PATIENCE).expect("schedule end gate timed out");
                    }
                    if let Some(Ok(fired)) = self.fired_override.lock().unwrap().as_mut() {
                        fired.retain(|(sid, _, _)| sid != &id);
                    }
                    if let Some(Ok(list)) = self.schedules_override.lock().unwrap().as_mut() {
                        list.retain(|item| item.get("id").and_then(serde_json::Value::as_str) != Some(id.as_str()));
                    }
                    Ok(CloudAnswer::Body(br#"{"deleted":true}"#.to_vec()))
                }
                CloudRoute::ScheduleChange => {
                    self.schedule_changes.fetch_add(1, Ordering::SeqCst);
                    let id = request.schedule().unwrap().as_str();
                    let body: serde_json::Value = serde_json::from_slice(request.body()).unwrap_or_default();
                    let enabled = body.get("enabled").and_then(serde_json::Value::as_bool).unwrap_or(false);
                    if let Some(hook) = self.on_schedule_change.lock().unwrap().as_ref() {
                        hook(id, enabled);
                    }
                    if self.schedule_change_ambiguous.load(Ordering::SeqCst) {
                        return Err(MutationFailure::Ambiguous {
                            correlation_id: String::from("patch"),
                            cause: AmbiguousCause::Transport,
                        });
                    }
                    let gate = self.schedule_change.lock().unwrap().take();
                    if let Some((entered, rx)) = gate {
                        *entered.0.lock().unwrap() = true;
                        entered.1.notify_all();
                        let reply = rx.lock().unwrap().recv_timeout(PATIENCE).expect("schedule change gate timed out");
                        if let Err(failure) = reply {
                            return Err(MutationFailure::definite(failure));
                        }
                    }
                    let view = serde_json::json!({
                        "id": id, "name": "云端计划", "cron": "0 9 * * *", "tz": "Asia/Shanghai",
                        "envelope": { "schema_version": 1, "idempotency_key": "cp-cloud", "autonomy": "pipeline",
                                      "kind": "research", "input": { "question": "检查" } },
                        "enabled": enabled, "next_fire_at": 1_784_700_000_000_i64, "last_job_id": null,
                        "consecutive_failures": 0, "disabled_reason": null, "created_at": 1, "updated_at": 1,
                    });
                    Ok(CloudAnswer::Body(view.to_string().into_bytes()))
                }
                CloudRoute::JobFiles => Ok(CloudAnswer::Body(br#"{"artifacts":[]}"#.to_vec())),
                CloudRoute::AccountOverview | CloudRoute::ArchiveKeywords => Err(MutationFailure::Ambiguous {
                    correlation_id: String::from("unused"),
                    cause: AmbiguousCause::Transport,
                }),
                route => panic!("nothing here asks for {route:?}"),
            }
        }

        fn reconcile_by_request_id(&self, _: AccountEpoch, _: &RequestId) -> ReconcileFinding {
            ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport }
        }
    }

    /// A clock whose monotonic half stands still while the machine sleeps, as on macOS.
    struct Clock {
        awake: ManualClock,
        slept_millis: AtomicI64,
        /// How far ahead of UTC the clock on the wall is, in minutes.
        wall: AtomicI32,
    }

    impl Clock {
        fn advance_millis(&self, millis: u32) {
            self.awake.advance_millis(millis);
        }

        fn sleep_millis(&self, millis: u32) {
            self.slept_millis.fetch_add(i64::from(millis), Ordering::SeqCst);
        }

        fn adjust_wall_millis(&self, delta_ms: i64) {
            self.slept_millis.fetch_add(delta_ms, Ordering::SeqCst);
        }
    }

    impl ClockPort for Clock {
        fn now_utc(&self) -> UtcTimestamp {
            let awake = self.awake.now_utc().epoch_millis();
            UtcTimestamp::from_epoch_millis(awake + self.slept_millis.load(Ordering::SeqCst))
        }

        fn monotonic(&self) -> MonotonicInstant {
            self.awake.monotonic()
        }

        fn local_offset_seconds(&self, _: UtcTimestamp) -> i32 {
            self.wall.load(Ordering::SeqCst) * 60
        }
    }

    type File = Arc<Mutex<Option<Vec<u8>>>>;

    fn read(file: &File) -> RawReadOutcome {
        file.lock().unwrap().clone().map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes)
    }

    /// The run ledger and the pending cloud runs of the data root, as they were last written.
    #[derive(Clone, Default)]
    struct Disk {
        automations: File,
        /// It takes nothing more.
        is_full: Arc<AtomicBool>,
        /// Fails exactly the next write, then clears itself.
        fail_next_write: Arc<AtomicBool>,
        cloud: Arc<[File; 2]>,
        hold_pending_stage: HeldStage,
    }

    impl Disk {
        fn cloud(&self, file: CloudStateFile) -> &File {
            &self.cloud[usize::from(file == CloudStateFile::PendingRuns)]
        }

        fn hold_next_pending_stage(&self) -> (Gate, std::sync::mpsc::Sender<()>) {
            hold_next(&self.hold_pending_stage)
        }
    }

    impl AutomationStoragePort for Disk {
        fn read(&self) -> Result<RawReadOutcome, StorageFailure> {
            Ok(read(&self.automations))
        }

        fn write(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            if self.is_full.load(Ordering::SeqCst) || self.fail_next_write.swap(false, Ordering::SeqCst) {
                return Err(MutationFailure::definite(StorageFailure::StorageFull));
            }
            let is_pending_stage = std::str::from_utf8(bytes)
                .is_ok_and(|text| text.contains("pending-stage") || text.contains("pending_stage"));
            let gate = if is_pending_stage { self.hold_pending_stage.lock().unwrap().take() } else { None };
            *self.automations.lock().unwrap() = Some(bytes.to_vec());
            is_held(gate);
            Ok(())
        }
    }

    impl CloudStoragePorts for Disk {
        fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
            Ok(read(self.cloud(file)))
        }

        fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            *self.cloud(file).lock().unwrap() = Some(bytes.to_vec());
            Ok(())
        }
    }

    struct Reversible;

    impl codepuppy_account::CredentialSealer for Reversible {
        fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, codepuppy_account::SealError> {
            Ok(plaintext.iter().map(|byte| byte ^ 0x5a).collect())
        }

        fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, codepuppy_account::SealError> {
            self.seal(sealed)
        }
    }

    /// What outlives the desktop.
    struct World {
        name: String,
        /// The folder it opens with.
        workspace: Option<&'static Path>,
        disk: Disk,
        clock: Arc<Clock>,
        ids: Arc<SequentialIdMint>,
        engines: Arc<Engines>,
        cloud: Arc<Cloud>,
        platform_catalog: bool,
        default_model: bool,
    }

    impl World {
        fn new(name: &str) -> Self {
            let awake = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
            // The last folder is kept in the data root, so no run finds that of the one before it.
            let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
            Self {
                name: format!("cp-automation-{started}-{name}"),
                workspace: None,
                disk: Disk::default(),
                clock: Arc::new(Clock { awake, slept_millis: AtomicI64::new(0), wall: AtomicI32::new(480) }),
                ids: Arc::default(),
                engines: Arc::default(),
                cloud: Arc::default(),
                platform_catalog: false,
                default_model: true,
            }
        }

        fn with_platform_catalog(mut self) -> Self {
            self.platform_catalog = true;
            self
        }

        fn without_default_model(mut self) -> Self {
            self.default_model = false;
            self
        }

        /// This process as the one of the data root, once the desktop before has gone.
        fn claim(&self) -> RunningInstance {
            let options = crate::LaunchOptions {
                mode: crate::LaunchMode::Window,
                data_root: Some(std::env::temp_dir().join(&self.name)),
                workspace: None,
                deep_links: Vec::new(),
            };
            match crate::claim_data_root(&options).unwrap() {
                codepuppy_platform::InstanceClaim::First(instance) => instance,
                taken => panic!("another desktop runs: {taken:?}"),
            }
        }

        /// The desktop, started over what is on disk. No window is open and nothing is restored yet.
        fn start(&self) -> DesktopHost {
            let host = self.assembled();
            host.answer_launches(self.claim()).unwrap();
            host
        }

        /// The same before it has the data root.
        fn assembled(&self) -> DesktopHost {
            let root = std::env::temp_dir().join(&self.name);
            let data_root = DataRootKey::of_path(&root);
            let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
            let composition =
                crate::compose_with_sealer(&layout, &EngineStorageRoots::IsolatedUnderDataRoot, Arc::new(Reversible))
                    .unwrap()
                    .with_package_sealer(Arc::new(Reversible));
            self.engines.services.get_or_init(|| composition.layout.path(LayoutKey::CustomProviders).to_path_buf());
            let mut environment = HostEnvironment::system(|_| None);
            environment.clock = self.clock.clone();
            environment.ids = self.ids.clone();
            environment.start = StartOrder::AfterFirstFrame;
            environment.cloud_transport = Some(self.cloud.clone());
            environment.workspace_fs = Some(Arc::new(codepuppy_platform::PlatformWorkspaceFs));
            let site = EngineSite {
                channel: BuildChannel::Dev,
                data_root,
                account_epoch: AccountEpoch::new(1),
                generation: EngineGeneration::new(1),
            };
            let (clock, ids) = (environment.clock.clone(), environment.ids.clone());
            let diagnostics = environment.diagnostics.clone();
            let engine = Arc::new(LazyEngine::new(self.engines.clone(), site, clock, ids, diagnostics));
            let at_rest = FileRegistrationSource::new(&composition.layout, EngineGeneration::new(1));
            environment.registration = Some(Box::new(LazyRegistration::new(Arc::clone(&engine), Box::new(at_rest))));
            environment.engine = Some(engine.clone());
            let mut config = crate::bootstrap::launch_config(self.workspace).unwrap();
            if self.default_model {
                let byok_provider = ProviderId::new("deepseek-byok").unwrap();
                config.catalog.configured_providers.push(byok_provider.clone());
                config.catalog.local_keyed_byok_providers.push(byok_provider.clone());
                let mut registered = self.engines.inbox.registered_models.lock().unwrap();
                if registered.is_empty() {
                    registered.push(EngineModelRef {
                        provider_id: byok_provider,
                        model_id: ModelId::new("deepseek-chat").unwrap(),
                    });
                }
            }
            if self.platform_catalog {
                use codepuppy_models::resolve::{CatalogModel, ModelCatalog};
                let default_id = ModelId::new("deepseek-v4-flash").unwrap();
                config.catalog.platform_provider_id = Some(ProviderId::new("codepuppy").unwrap());
                config.catalog.catalog = Some(ModelCatalog {
                    default_platform_model: Some(default_id.clone()),
                    platform_models: vec![CatalogModel {
                        id: default_id,
                        name: String::from("DeepSeek V4 Flash"),
                        variants: Vec::new(),
                    }],
                    byok_providers: config
                        .catalog
                        .catalog
                        .take()
                        .map(|existing| existing.byok_providers)
                        .unwrap_or_default(),
                });
            }
            let host = composition.desktop_host(config, environment);
            if self.default_model
                && !composition.layout.path(LayoutKey::ByokKeys).exists()
                && let Some(account) = host.account_service()
            {
                let _ = account.apply(codepuppy_account::Command::SetByokKey {
                    provider: ProviderId::new("deepseek").unwrap(),
                    api_key: codepuppy_contracts::primitives::Redacted::new(String::from("sk-test-default")),
                });
            }

            let scheduled = engine.automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
            let automations =
                AutomationHost::unread(Box::new(self.disk.clone()), Some(Arc::new(scheduled)), Some(engine));
            let mut core = host.core.borrow_mut();
            let (ids, clock) = (Arc::clone(&core.kernel.ids), Arc::clone(&core.kernel.clock));
            core.automation = AutomationScope::start(automations, ids, clock);
            core.cloud.set_storage(Arc::new(self.disk.clone()));
            drop(core);
            host
        }

        /// The desktop as the operating system starts it for its schedule alone: no window.
        fn start_for_schedule(&self) -> DesktopHost {
            let host = self.start();
            let plan = BackgroundPlan { id: String::from("schedule"), revision: 1 };
            assert_eq!(host.resume_background_schedule(&plan), BackgroundResume::Resumed);
            host
        }

        /// Records an automation that is due in an hour and may work for long, then ends the desktop again.
        fn with_hourly(self) -> Self {
            let host = self.start();
            host.upsert_automation(self.hourly()).unwrap();
            let edit = TaskEdit { max_minutes: Some(120), ..TaskEdit::default() };
            host.core
                .borrow_mut()
                .automation_inline(|host, ids, clock| host.update(&hourly(), edit, ids, clock))
                .unwrap();
            self
        }

        fn hourly(&self) -> AutomationTask {
            AutomationTask {
                id: hourly(),
                name: String::from("brief"),
                prompt: String::from("write the brief"),
                enabled: true,
                schedule: ScheduleSpec::Interval { every_minutes: 60 },
                catch_up: CatchUpPolicy::SkipMissed,
                anchor: self.clock.now_utc(),
                next_due: None,
            }
        }

        /// Records an automation on `schedule`, then ends the desktop again. It is 13:46 on the wall.
        fn with(self, schedule: ScheduleSpec) -> Self {
            self.start().upsert_automation(AutomationTask { schedule, ..self.hourly() }).unwrap();
            self
        }

        fn inbox(&self) -> &Inbox {
            &self.engines.inbox
        }

        fn pass(&self, time: Duration) {
            self.clock.advance_millis(u32::try_from(time.as_millis()).unwrap());
        }
    }

    fn hourly() -> AutomationId {
        AutomationId::new("hourly").unwrap()
    }

    fn report() -> PreviewResourceRef {
        let workspace_id = WorkspaceId::new("wrk_reports").unwrap();
        PreviewResourceRef::WorkspaceFile { workspace_id, relative_path: String::from("brief.md") }
    }

    fn completed() -> TurnOutcome {
        TurnOutcome::Completed { report: report() }
    }

    // ── driving the host ────────────────────────────────────────────────────────────────────

    /// What keeps the application going, window or not: the schedule, then what the background did.
    fn turn(host: &DesktopHost) {
        host.poll_automation_schedule();
        host.poll_background();
        std::thread::sleep(Duration::from_millis(1));
    }

    fn drive(host: &DesktopHost, what: &str, done: impl Fn(&DesktopHost) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(host) {
            assert!(Instant::now() < deadline, "{what} did not happen: {:?}", runs(host));
            turn(host);
        }
    }

    /// Goes on until everything handed to the background has ended, and then for a while longer.
    fn rest(host: &DesktopHost) {
        drive(host, "rest", |host| host.pending_background_jobs() == 0);
        (0..20).for_each(|_| turn(host));
        drive(host, "rest", |host| host.pending_background_jobs() == 0);
    }

    fn runs(host: &DesktopHost) -> Vec<RunRecord> {
        host.automation_snapshot().map(|state| state.runs).unwrap_or_default()
    }

    fn only_run(host: &DesktopHost) -> RunRecord {
        let runs = runs(host);
        assert_eq!(runs.len(), 1, "{runs:?}");
        runs[0].clone()
    }

    fn runs_now(host: &DesktopHost) -> bool {
        runs(host).last().is_some_and(|run| matches!(run.phase, RunPhase::Running { .. }))
    }

    fn has_ended(host: &DesktopHost) -> bool {
        runs(host).last().is_some_and(|run| run.phase.is_terminal())
    }

    /// A window on the automations page, drawn with everything restored.
    fn open(host: &DesktopHost) -> (WindowId, Runtime<crate::WindowShell>) {
        let shell = host.open_window(Surface::Automations);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 2000.0), Env::new(false, 2.0));
        rt.frame(0.0);
        host.schedule_l2_restore();
        host.flush_background();
        redraw(&mut rt);
        (window, rt)
    }

    /// [`open`] while the engine that is warmed up for it still starts, and goes on starting until it is let go.
    fn open_as_it_starts(world: &World, host: &DesktopHost) -> (WindowId, Runtime<crate::WindowShell>) {
        world.engines.hold(true);
        let shell = host.open_window(Surface::Automations);
        let window = shell.window();
        let mut rt = shell.headless((960.0, 2000.0), Env::new(false, 2.0));
        assert_eq!(world.engines.starts(), [], "nothing starts before the first frame");
        rt.frame(0.0);
        drive(host, "the start", |_| world.engines.starts().len() == 1);
        redraw(&mut rt);
        (window, rt)
    }

    fn redraw(rt: &mut Runtime<crate::WindowShell>) {
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
    }

    fn press(rt: &mut Runtime<crate::WindowShell>, key: &str) {
        redraw(rt);
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is not drawn"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        redraw(rt);
    }

    /// The text of the element `key` as it is drawn now.
    fn drawn(rt: &mut Runtime<crate::WindowShell>, key: &str) -> Option<String> {
        redraw(rt);
        rt.elements().into_iter().find(|element| element.key.as_deref() == Some(key)).and_then(|element| element.text)
    }

    /// Clicks into the text field `field` and types `text` on the keyboard.
    fn type_into(rt: &mut Runtime<crate::WindowShell>, field: &str, text: &str) {
        press(rt, field);
        rt.key(KeyEvent { key: Key::Text(text.to_owned()), mods: Mods::NONE });
        redraw(rt);
    }

    /// Opens the menu of the button `key` and chooses the entry at `index`.
    fn choose(rt: &mut Runtime<crate::WindowShell>, key: &str, index: usize) {
        press(rt, key);
        press(rt, &codepuppy_ui::components::menu_item_key(key, index));
    }

    /// Opens the report of the run at the top.
    fn shows_report(rt: &mut Runtime<crate::WindowShell>) {
        press(rt, "automation/result#0");
        press(rt, "automation/run-report");
    }

    /// Chooses the option at `index` of the list `key`.
    fn select(rt: &mut Runtime<crate::WindowShell>, key: &str, index: usize) {
        press(rt, key);
        press(rt, &format!("{key}#{index}"));
    }

    /// What `message` says in the language the tests run in.
    fn said(message: Message) -> String {
        codepuppy_ui::I18nCatalog::new(Locale::ZhCn).text(message).to_owned()
    }

    fn tasks(host: &DesktopHost) -> Vec<AutomationTask> {
        host.automation_snapshot().unwrap().tasks
    }

    const SENTENCE: &str = feature_automation::TextInput::Sentence.key();

    // ── the schedule ────────────────────────────────────────────────────────────────────────

    #[test]
    fn a_due_slot_runs_to_its_end_with_no_window_open_on_the_engine_of_the_conversations() {
        let world = World::new("windowless").with_hourly();
        let host = world.start_for_schedule();
        rest(&host);
        assert!(!host.poll_automation_schedule(), "nothing is due yet");
        assert_eq!(world.engines.starts(), [], "waiting for a slot takes no engine");

        assert!(!host.core.borrow().start.account_known(), "nor whose computer this is");
        world.clock.advance_millis(HOUR);
        let signed_in_first = |host: &DesktopHost| {
            let looked = host.core.borrow().start.account_known();
            assert!(looked || world.engines.starts().is_empty(), "an engine started before anybody knew for whom");
            runs_now(host)
        };
        drive(&host, "the run", signed_in_first);
        let run = only_run(&host);
        rest(&host);
        assert!(runs_now(&host), "that the engine took the prompt is no success");
        world.clock.advance_millis(HOUR / 2);
        rest(&host);
        assert_eq!(world.engines.stops(), 0, "a run that takes long keeps its engine");

        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        assert_eq!(
            only_run(&host),
            RunRecord { phase: RunPhase::Succeeded { report: report() }, updated_at: world.clock.now_utc(), ..run }
        );
        assert_eq!(world.inbox().counts(), (1, 1, 1));
        assert_eq!(world.engines.starts(), [EnginePurpose::Interactive]);
        assert!(host.core.borrow().windows.ids().is_empty());

        // Nothing holds the engine any more, and the next slot is a run of its own.
        world.clock.advance_millis(HOUR / 2);
        drive(&host, "the next run", |host| runs(host).len() == 2 && runs_now(host));
        assert_eq!(world.inbox().counts(), (2, 2, 2));
    }

    /// What a run answered was paid for: a read that failed as it ended is made again, here and after a restart.
    #[test]
    fn an_answer_that_could_not_be_read_as_its_run_ended_is_read_a_moment_later() {
        let world = World::new("answer-read-again").with_hourly();
        let host = world.start();
        let (_window, mut rt) = open(&host);
        rest(&host);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        world.inbox().say("三处改动，都已合并");
        world.inbox().fail_report_reads.store(1, Ordering::SeqCst);
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        let mut said = vec![only_run(&host).summary];
        world.pass(FOLLOW_EVERY);
        rest(&host);
        said.push(only_run(&host).summary);
        let read = Some(String::from("三处改动，都已合并"));
        assert_eq!((said, drawn(&mut rt, "automation/run-0-result")), (vec![None, read.clone()], read));
        assert_eq!(world.inbox().counts(), (1, 1, 1), "it is not run again for that");
        host.shutdown(PATIENCE);
    }

    #[test]
    fn the_schedule_of_the_operating_system_runs_a_due_slot_to_its_end_by_itself() {
        let world = World::new("by-itself").with_hourly();
        let host = world.start();
        world.clock.advance_millis(HOUR);
        let plan = BackgroundPlan { id: String::from("schedule"), revision: 1 };
        let deadline = Instant::now() + PATIENCE;
        // Only the turn itself moves on; nobody polls, presses or wakes anything.
        let ended = || {
            assert!(Instant::now() < deadline, "the run did not end: {:?}", runs(&host));
            if runs_now(&host) && world.inbox().counts() == (1, 1, 1) {
                world.inbox().finish(&only_run(&host), completed());
                world.pass(FOLLOW_EVERY);
            }
            has_ended(&host)
        };
        assert_eq!(host.run_background_schedule(&plan, ended), BackgroundResume::Resumed);
        assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
        assert_eq!((world.inbox().counts(), world.engines.starts()), ((1, 1, 1), vec![EnginePurpose::Interactive]));
        assert!(host.core.borrow().windows.ids().is_empty());

        let idle = World::new("nothing-scheduled").start();
        let never = || panic!("without a schedule there is nothing to stay for");
        assert_eq!(idle.run_background_schedule(&plan, never), BackgroundResume::NothingScheduled);
    }

    #[test]
    fn an_open_window_keeps_the_schedule_going_whatever_page_it_shows() {
        let world = World::new("window-only").with_hourly();
        let host = world.start();
        let mut rt = host.open_window(Surface::Settings).headless((960.0, 900.0), Env::new(false, 2.0));
        rt.frame(0.0);
        host.schedule_l2_restore();
        world.clock.advance_millis(HOUR);
        let deadline = Instant::now() + PATIENCE;
        while !has_ended(&host) {
            assert!(Instant::now() < deadline, "the frames did not run the slot: {:?}", runs(&host));
            // Nothing but the frames the window draws anyway.
            rt.frame(1.0 / 60.0);
            std::thread::sleep(Duration::from_millis(1));
            if runs_now(&host) && world.inbox().counts() == (1, 1, 1) {
                world.inbox().finish(&only_run(&host), completed());
                world.pass(FOLLOW_EVERY);
            }
        }
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    /// The system starts the process for its schedule, and the lane has no place to read that. It is read all the same:
    /// what is due now is all the process is there for.
    #[test]
    fn a_schedule_is_resumed_though_its_lane_has_no_place_to_read_it() {
        let world = World::new("resumed-full").with_hourly();
        let host = world.start();
        // What it has done takes its places until somebody takes it back, which only the resume does here.
        drop(host.core.borrow_mut().fill_lane(LaneName::Automation));
        let plan = BackgroundPlan { id: String::from("schedule"), revision: 1 };
        assert_eq!(host.resume_background_schedule(&plan), BackgroundResume::Resumed);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
    }

    #[test]
    fn a_due_slot_is_left_to_the_process_that_has_the_data_root() {
        let world = World::new("not-its-own").with_hourly();
        let host = world.assembled();
        let plan = BackgroundPlan { id: String::from("schedule"), revision: 1 };
        assert_eq!(host.resume_background_schedule(&plan), BackgroundResume::Resumed);
        world.clock.advance_millis(HOUR);
        for _ in 0..50 {
            host.on_system_wake();
            host.poll_automation_schedule();
        }
        assert_eq!((host.tick_automations(), runs(&host).len()), (Ok(0), 0));
        assert_eq!(world.inbox().counts(), (0, 0, 0));

        host.answer_launches(world.claim()).unwrap();
        drive(&host, "the run", runs_now);
        assert_eq!(runs(&host).len(), 1);
    }

    #[test]
    fn a_burst_of_wakes_and_polls_starts_a_due_slot_once() {
        let world = World::new("burst").with_hourly();
        let host = world.start_for_schedule();
        world.engines.hold(true);
        world.clock.advance_millis(HOUR);
        let handed_over = (0..50).filter(|_| host.on_system_wake() | host.poll_automation_schedule()).count();
        assert_eq!(handed_over, 1, "while the slot is on its way there is nothing to do");
        world.engines.hold(false);
        drive(&host, "the run", runs_now);
        let run = only_run(&host);
        for _ in 0..50 {
            host.on_system_wake();
            turn(&host);
        }
        rest(&host);
        assert_eq!(only_run(&host).run_id, run.run_id);

        // The same burst after a restart in the same slot.
        drop(host);
        let host = world.start_for_schedule();
        for _ in 0..50 {
            host.on_system_wake();
            turn(&host);
        }
        rest(&host);
        assert_eq!((only_run(&host).run_id, only_run(&host).staged), (run.run_id, run.staged));
        assert_eq!(world.inbox().counts(), (1, 1, 1), "one slot, one execution");
    }

    #[test]
    fn a_wake_after_sleeping_through_slots_follows_the_catch_up_rule_once() {
        let world = World::new("slept").with_hourly();
        let host = world.start_for_schedule();
        world.clock.advance_millis(3 * HOUR + HOUR / 2);
        host.on_system_wake();
        rest(&host);
        assert_eq!((runs(&host), world.engines.starts()), (Vec::new(), Vec::new()), "missed slots take no engine");
        assert!(!host.on_system_wake(), "they are settled");
        world.clock.advance_millis(HOUR / 2);
        host.on_system_wake();
        drive(&host, "the slot after the sleep", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    /// What came due starts with the word of the system, and not with the next look at the clock.
    #[test]
    fn a_wake_the_system_tells_of_starts_what_came_due() {
        let world = World::new("told-of-a-wake").with_hourly();
        let host = world.start_for_schedule();
        rest(&host);
        host.power_changed(PowerChange::WillSleep);
        world.clock.advance_millis(HOUR);
        host.power_changed(PowerChange::Woke { for_user: false });
        assert!(!host.on_system_wake(), "it is on its way already");
        drive(&host, "the run", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    /// While it sleeps the computer lets its programs run for a moment now and then. An engine that says nothing in all
    /// that time is not taken for one nothing comes from any more, and has some time to find its feet after that.
    #[test]
    fn an_engine_is_not_held_to_the_time_the_computer_sleeps() {
        let world = World::new("engine-sleeps").with_hourly();
        let host = world.start_for_schedule();
        world.engines.state.lock().unwrap().signs = Some(1);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        let passes = |seconds: u64| {
            for _ in 0..seconds / 5 {
                world.pass(Duration::from_secs(5));
                turn(&host);
            }
        };
        host.power_changed(PowerChange::WillSleep);
        passes(600);
        host.power_changed(PowerChange::Woke { for_user: true });
        passes(145);
        rest(&host);
        assert_eq!(world.engines.stops(), 0);
        passes(5);
        drive(&host, "the end of the engine", |_| world.engines.stops() == 1);
    }

    #[test]
    fn a_sleep_is_noticed_by_the_poll_alone_and_looks_a_run_up_at_once() {
        let world = World::new("sleep-noticed").with_hourly();
        let host = world.start_for_schedule();
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        world.pass(FOLLOW_EVERY);
        rest(&host);
        world.inbox().finish(&only_run(&host), completed());
        rest(&host);
        assert!(runs_now(&host), "it was looked up a moment ago");
        // Nobody says that the machine slept, and no time passed for the monotonic clock.
        world.clock.sleep_millis(HOUR / 2);
        drive(&host, "the end", has_ended);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    /// A run that begins as the application ends would only be cut off. The next start finds it due.
    #[test]
    fn nothing_that_is_due_begins_as_the_application_ends() {
        let world = World::new("ends-first").with_hourly();
        let host = world.start_for_schedule();
        rest(&host);
        world.clock.advance_millis(HOUR);
        host.core.borrow_mut().kernel.is_ending = true;
        for _ in 0..20 {
            assert!(!host.poll_automation_schedule());
            rest(&host);
        }
        assert_eq!((runs(&host).len(), world.engines.starts().len()), (0, 0));
        host.core.borrow_mut().kernel.is_ending = false;
        drive(&host, "the run", runs_now);
    }

    #[test]
    fn an_engine_that_does_not_start_leaves_the_slot_due_and_the_page_says_why() {
        let world = World::new("start-fails").with_hourly();
        let host = world.start();
        let (window, _rt) = open(&host);
        let elsewhere = host.open_window(Surface::Settings).window();
        let warmed_up = world.engines.starts().len();
        world.engines.fail_next();
        world.clock.advance_millis(HOUR);
        drive(&host, "the refusal", |host| host.job_error(window).is_some());
        assert_eq!(host.job_error(window), Some(AutomationError::EngineOffline.into()));
        assert_eq!(host.job_error(elsewhere), None);
        rest(&host);
        let asked = || world.engines.starts().len() - warmed_up;
        let not_started = RunPhase::Failed { reason: RunFailureReason::NotStarted };
        assert_eq!((only_run(&host).phase, asked()), (not_started, 1), "nobody asks again yet");

        world.pass(RETRY_AFTER);
        drive(&host, "the run", runs_now);
        assert_eq!((world.inbox().counts(), asked()), ((1, 1, 1), 2));
        assert_eq!(runs(&host).len(), 1, "it takes the place of what was on record");
    }

    /// No engine starts for what is due, and the lane has no place for that just then. It is on record at the next look
    /// all the same: soon after, the slot is so long past that nobody tries it again.
    #[test]
    fn a_start_that_failed_is_on_record_once_the_lane_has_a_place() {
        let world = World::new("unstarted-full").with_hourly();
        let host = world.start();
        let (window, _rt) = open(&host);
        let warmed_up = world.engines.starts().len();
        world.engines.fail_next();
        world.engines.hold(true);
        // Ten seconds before it is late.
        world.clock.advance_millis(HOUR + 110_000);
        drive(&host, "the start", |_| world.engines.starts().len() > warmed_up);
        // Nothing from before gives its place back in the meantime.
        host.core.borrow_mut().empty_lane(LaneName::Automation);
        let held = host.core.borrow_mut().fill_lane(LaneName::Automation);
        world.engines.hold(false);
        drive(&host, "the refusal", |host| host.job_error(window).is_some());
        drop(held);
        host.core.borrow_mut().empty_lane(LaneName::Automation);
        assert_eq!(runs(&host), [], "there was no place");
        rest(&host);
        assert_eq!(only_run(&host).phase, RunPhase::Failed { reason: RunFailureReason::NotStarted });
        world.pass(RETRY_AFTER);
        rest(&host);
        assert_eq!(runs(&host).len(), 1, "nobody starts it any more, and it is still told of");
    }

    #[test]
    fn nine_in_the_morning_is_nine_on_the_wall_wherever_the_computer_is() {
        let world = World::new("wall").with(ScheduleSpec::cron("0 9 * * *").unwrap());
        let host = world.start();
        let (_, mut rt) = open(&host);
        assert_eq!(drawn(&mut rt, "automation/schedule").as_deref(), Some("每天 09:00"));
        assert_eq!(drawn(&mut rt, "automation/next-run").as_deref(), Some("明天 09:00"));

        // It is flown to New York, where it is one o'clock at night.
        world.clock.wall.store(-300, Ordering::SeqCst);
        rest(&host);
        assert_eq!(runs(&host), []);
        world.pass(ZONE_EVERY);
        rest(&host);
        assert_eq!(drawn(&mut rt, "automation/next-run").as_deref(), Some("今天 09:00"));
        assert!(!host.poll_automation_schedule(), "the zone was read a moment ago");
        world.pass(Duration::from_secs(8 * 3600));
        rest(&host);
        assert_eq!(runs(&host), [], "it is not nine there yet");
        world.pass(Duration::from_secs(5 * 60));
        drive(&host, "the run at nine", runs_now);
        assert_eq!(drawn(&mut rt, "automation/next-run").as_deref(), Some("明天 09:00"));
        assert_eq!(drawn(&mut rt, "automation/run-0-started").as_deref(), Some("今天 09:01"));
    }

    #[test]
    fn a_press_pauses_all_and_what_passed_meanwhile_is_not_made_up_for() {
        let world = World::new("paused").with_hourly();
        let host = world.start();
        let (_, mut rt) = open(&host);
        let warmed_up = world.engines.starts();
        press(&mut rt, PAUSE_KEY);
        rest(&host);
        assert!(host.automation_snapshot().unwrap().paused);
        assert_eq!(drawn(&mut rt, "automation/next-run").as_deref(), Some("已暂停"));
        world.clock.advance_millis(3 * HOUR);
        host.on_system_wake();
        rest(&host);
        assert_eq!((runs(&host), world.engines.starts()), (Vec::new(), warmed_up));

        // What the user starts runs all the same.
        press(&mut rt, "automation/run-now");
        drive(&host, "the run", runs_now);
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);

        press(&mut rt, PAUSE_KEY);
        rest(&host);
        assert_eq!(runs(&host).len(), 1, "no slot of the pause is made up for");
        world.clock.advance_millis(HOUR);
        drive(&host, "the next slot", |host| runs(host).len() == 2);
    }

    // ── a start by the system ───────────────────────────────────────────────────────────────

    /// The times the system starts the application at for the hourly task, which was made 40 seconds after
    /// 13:46.
    fn each_hour() -> Vec<WakeTimes> {
        vec![WakeTimes::At(vec![WakeTime { month: None, day: None, weekday: None, hour: None, minute: Some(47) }])]
    }

    #[test]
    fn the_system_hears_when_the_application_has_to_be_there_once_for_every_change() {
        let world = World::new("jobs").with_hourly();
        let jobs = Jobs::left_for(world.hourly(), &LocalZone::fixed(480));
        assert_eq!(jobs.times(), each_hour());
        let host = world.start();
        host.wake_by(jobs.wakes());
        // Before the ledger was read nobody knows what is due, and the jobs of the last run stay.
        host.on_system_wake();
        rest(&host);
        assert_eq!((jobs.times(), jobs.asked()), (each_hour(), 0));
        let (_, mut rt) = open(&host);
        rest(&host);
        assert_eq!((jobs.times(), jobs.asked()), (each_hour(), 1));
        // A run changes nothing of it.
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        rest(&host);
        assert_eq!(jobs.asked(), 1);

        press(&mut rt, PAUSE_KEY);
        rest(&host);
        assert_eq!(jobs.times(), []);
        jobs.refuse(Some(SystemFailure::NotPermitted));
        press(&mut rt, PAUSE_KEY);
        rest(&host);
        assert_eq!((jobs.times(), jobs.asked()), (Vec::new(), 2), "whoever turned it off is not asked again");
        jobs.refuse(None);
        press(&mut rt, "automation/enabled");
        rest(&host);
        press(&mut rt, "automation/enabled");
        // What was changed last is told although the application quits at once.
        host.shutdown(PATIENCE);
        assert_eq!(jobs.times(), each_hour());
    }

    // ── the end of a run ────────────────────────────────────────────────────────────────────

    /// The hourly run in `host` ends as `outcome` says.
    fn run_to_end(world: &World, host: &DesktopHost, outcome: TurnOutcome) -> RunRecord {
        let before = runs(host).len();
        world.clock.advance_millis(HOUR);
        drive(host, "the run", |host| runs(host).len() > before && runs_now(host));
        world.inbox().finish(runs(host).last().unwrap(), outcome);
        world.pass(FOLLOW_EVERY);
        drive(host, "the end", has_ended);
        rest(host);
        runs(host).last().unwrap().clone()
    }

    #[test]
    fn the_end_of_a_run_is_told_with_a_sound_and_a_click_on_it_opens_the_run() {
        let world = World::new("told").with_hourly();
        let center = Center::with(NotificationPermission::Allowed);
        let host = world.start();
        host.notify_by(center.notices());
        let (window, mut rt) = open(&host);
        let run = run_to_end(&world, &host, completed());
        let target = NotificationTarget::Run { automation: hourly(), run: run.run_id.clone() };
        let told = center.shown();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!((told[0].title.as_str(), told[0].body.as_str()), ("⏱ brief", "已完成"));
        assert_eq!((told[0].sound, &told[0].target), (true, &target));

        host.set_surface(window, Surface::Settings);
        center.click(&told[0]);
        let deadline = Instant::now() + PATIENCE;
        while host.preview_pane(window).is_none_or(|pane| pane.current().is_none()) {
            assert!(Instant::now() < deadline, "the click opened nothing");
            redraw(&mut rt);
        }
        assert_eq!(host.preview_pane(window).unwrap().current().unwrap().resource, report());

        // One that failed is on its page, and another task of the user stays quiet.
        world.inbox().say("第一行");
        let failed = run_to_end(&world, &host, TurnOutcome::Failed);
        assert_eq!((center.shown()[1].body.as_str(), failed.summary), ("没能完成", None));
        host.set_surface(window, Surface::Settings);
        center.click(&center.shown()[1]);
        redraw(&mut rt);
        assert!(host.shows(window, Surface::Automations));
        let quiet = TaskEdit { notify: Some(false), ..TaskEdit::default() };
        host.core.borrow_mut().automation_inline(|host, ids, clock| host.update(&hourly(), quiet, ids, clock)).unwrap();
        assert_eq!(run_to_end(&world, &host, completed()).summary.as_deref(), Some("第一行"));
        assert_eq!(center.shown().len(), 2);
    }

    /// An hourly run that has ended, which nobody has looked up, and the desktop that is asked to.
    fn ended_unseen(world: &World, center: &Arc<Center>) -> DesktopHost {
        let host = world.start_for_schedule();
        host.notify_by(center.notices());
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        rest(&host);
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        host
    }

    /// How the only run stands on the disk.
    fn on_disk(world: &World) -> RunPhase {
        AutomationService::load(&world.disk).unwrap().snapshot().runs[0].phase.clone()
    }

    #[test]
    fn a_run_that_is_found_ended_while_the_process_ends_is_told_as_well() {
        let world = World::new("told-last").with_hourly();
        let center = Center::with(NotificationPermission::Allowed);
        let host = ended_unseen(&world, &center);
        assert!(host.poll_automation_schedule());
        // The lane found it before the engine went, and nobody looked at what the lane found.
        let deadline = Instant::now() + PATIENCE;
        while !on_disk(&world).is_terminal() {
            assert!(Instant::now() < deadline, "it is not looked up");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(center.shown().len(), 0);
        host.shutdown(PATIENCE);
        assert_eq!(center.shown().len(), 1);
    }

    /// The engines go first as the process ends, and a look that comes after that finds none to ask. It says nothing
    /// of the run then, which the next start finds ended and tells of.
    #[test]
    fn a_run_nobody_could_look_up_as_the_process_ended_is_told_once_at_the_next_start() {
        let world = World::new("told-next").with_hourly();
        let center = Center::with(NotificationPermission::Allowed);
        let host = ended_unseen(&world, &center);
        let held = host.core.borrow_mut().hold_lane(LaneName::Automation);
        assert!(host.poll_automation_schedule());
        let lets_go = {
            let engines = Arc::clone(&world.engines);
            std::thread::spawn(move || {
                let deadline = Instant::now() + PATIENCE;
                while engines.stops() == 0 && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(1));
                }
                drop(held);
            })
        };
        host.shutdown(PATIENCE);
        lets_go.join().unwrap();
        drop(host);
        assert!(matches!(on_disk(&world), RunPhase::Running { .. }), "nobody knows better: {:?}", on_disk(&world));
        assert_eq!(center.shown().len(), 0);

        let host = world.start_for_schedule();
        host.notify_by(center.notices());
        drive(&host, "the end", has_ended);
        rest(&host);
        assert!(matches!(only_run(&host).phase, RunPhase::Succeeded { .. }));
        assert_eq!(center.shown().len(), 1);
        host.shutdown(PATIENCE);
        assert_eq!(center.shown().len(), 1, "it is told once");
    }

    #[test]
    fn the_first_end_of_a_run_asks_whether_it_may_be_told_and_nobody_else_does() {
        let world = World::new("asked").with_hourly();
        let center = Center::with(NotificationPermission::NotAsked);
        let host = world.start();
        host.notify_by(center.notices());
        let (_, _rt) = open(&host);
        rest(&host);
        assert_eq!(center.asked(), 0, "nothing has ended yet");
        run_to_end(&world, &host, completed());
        assert_eq!((center.asked(), center.shown()), (1, Vec::new()));
        center.answer(NotificationPermission::Allowed);
        assert_eq!(center.shown().len(), 1, "it is told once that is allowed");
        center.answer(NotificationPermission::Denied);
        run_to_end(&world, &host, completed());
        assert_eq!((center.asked(), center.shown().len()), (0, 1), "whoever said no is not asked again");
    }

    #[test]
    fn a_click_that_starts_the_application_shows_the_run_once_the_automations_are_read() {
        let world = World::new("clicked").with_hourly();
        let host = world.start_for_schedule();
        let run = run_to_end(&world, &host, completed());
        host.shutdown(PATIENCE);
        drop(host);
        let center = Center::with(NotificationPermission::Allowed);
        let host = world.start();
        host.notify_by(center.notices());
        let ended = EndedRun { run, name: String::from("brief"), notify: true };
        center.click(&automation_binding::notice(&ended, Locale::ZhCn));
        let mut rt = host.open_window(Surface::Models).headless((960.0, 900.0), Env::new(false, 2.0));
        let window = host.open_windows()[0].window();
        let deadline = Instant::now() + PATIENCE;
        while host.preview_pane(window).is_none_or(|pane| pane.current().is_none()) {
            assert!(Instant::now() < deadline, "the run was lost");
            rt.frame(1.0 / 60.0);
            host.schedule_l2_restore();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(host.preview_pane(window).unwrap().current().unwrap().resource, report());
        assert_eq!(center.shown(), [], "what ended before is no news");
    }

    #[test]
    fn a_ledger_nobody_can_read_and_a_process_beside_the_one_of_the_data_root_leave_the_jobs_alone() {
        let world = World::new("jobs-unread").with_hourly();
        let jobs = Jobs::left_for(world.hourly(), &LocalZone::fixed(480));
        let beside = world.assembled();
        beside.wake_by(jobs.wakes());
        beside.resume_background_schedule(&BackgroundPlan { id: String::from("beside"), revision: 1 });
        (0..20).for_each(|_| turn(&beside));
        beside.shutdown(PATIENCE);
        *world.disk.automations.lock().unwrap() = Some(b"{ torn".to_vec());
        let host = world.start();
        host.wake_by(jobs.wakes());
        let (_, _rt) = open(&host);
        rest(&host);
        host.shutdown(PATIENCE);
        assert_eq!((jobs.asked(), jobs.times()), (0, each_hour()));
    }

    /// Beside a process that waits for a run: the engine ends every turn that runs.
    fn ends_every_turn(world: &World) -> impl Drop + use<> {
        ends_every_turn_as(world, completed())
    }

    fn ends_every_turn_as(world: &World, outcome: TurnOutcome) -> impl Drop + use<> {
        struct Ends(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);
        impl Drop for Ends {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
                self.1.take().unwrap().join().unwrap();
            }
        }
        let over = Arc::new(AtomicBool::new(false));
        let (engines, clock, stop) = (world.engines.clone(), world.clock.clone(), over.clone());
        let ends = move || {
            while !stop.load(Ordering::SeqCst) {
                let mut items = engines.inbox.items.lock().unwrap();
                for item in items.values_mut().filter(|item| matches!(item, Item::Running)) {
                    *item = Item::Finished(outcome.clone());
                }
                drop(items);
                clock.advance_millis(200);
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        Ends(over, Some(std::thread::spawn(ends)))
    }

    /// What becomes of a wake. One that stays more than three times as long as it may, on the clock of
    /// `world`, is ended as a user would: by opening the application.
    fn woken(world: &World, host: &DesktopHost) -> Woken {
        let (clock, over) = (world.clock.clone(), Arc::new(AtomicBool::new(false)));
        let latest = clock.now_utc().epoch_millis() + 3 * i64::try_from(GIVES_UP_AFTER.as_millis()).unwrap();
        // Where nothing moves that clock.
        let until = Instant::now() + Duration::from_secs(60);
        std::thread::scope(|scope| {
            scope.spawn({
                let over = over.clone();
                move || {
                    while !over.load(Ordering::SeqCst) {
                        if clock.now_utc().epoch_millis() > latest || Instant::now() > until {
                            starts_again(world, crate::LaunchMode::Window);
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            });
            let woken = host.run_woken();
            over.store(true, Ordering::SeqCst);
            woken
        })
    }

    #[test]
    fn a_process_the_system_starts_does_what_is_due_without_a_window_and_ends() {
        let world = World::new("woken").with_hourly();
        let (jobs, center) = (Arc::new(Jobs::default()), Center::with(NotificationPermission::Allowed));
        world.clock.advance_millis(HOUR);
        let host = world.start();
        host.wake_by(jobs.wakes());
        host.notify_by(center.notices());
        let ends = ends_every_turn(&world);
        assert_eq!(woken(&world, &host), Woken::Done);
        drop(ends);
        assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
        assert_eq!(center.shown().len(), 1, "the user hears of it before the process ends");
        assert_eq!(world.inbox().counts(), (1, 1, 1));
        assert!(host.core.borrow().windows.ids().is_empty());
        host.shutdown(PATIENCE);
        assert_eq!(jobs.times(), each_hour(), "the next time is told as well");
        drop(host);

        // The next one comes when nothing is due.
        let host = world.start();
        let since = Instant::now();
        assert_eq!(woken(&world, &host), Woken::Done);
        assert!(since.elapsed() < Duration::from_secs(3), "it stays {:?}", since.elapsed());
        assert_eq!((runs(&host).len(), world.engines.starts().len()), (1, 1));
        // And one without anything to do at all.
        let idle = World::new("woken-for-nothing");
        assert_eq!(woken(&idle, &idle.start()), Woken::Done);
    }

    /// What `host` restored before it asked for its first engine.
    fn restored_first(host: &DesktopHost) -> BTreeSet<String> {
        let entries = host.runtime_diagnostics().activations();
        entries.into_iter().take_while(|entry| entry.kind.is_none()).map(|entry| entry.record.subject).collect()
    }

    /// A5: an engine finds the extensions, their connectors and the models of the user as after a normal start.
    #[test]
    fn a_wake_restores_what_a_normal_start_does_before_its_first_run() {
        let normal = World::new("restored-normally").with_hourly();
        let host = normal.start();
        let (_, _rt) = open(&host);
        normal.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        let mut expected = restored_first(&host);
        assert!(expected.remove("window-layout"), "only a window has use for that: {expected:?}");
        assert!(["model-catalog", "sqlite", "scheduler"].iter().all(|part| expected.contains(*part)), "{expected:?}");

        let world = World::new("restored-woken").with_hourly();
        world.clock.advance_millis(HOUR);
        let host = world.start();
        let ends = ends_every_turn(&world);
        assert_eq!(woken(&world, &host), Woken::Done);
        drop(ends);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
        assert_eq!(restored_first(&host), expected);
        assert!(host.core.borrow().models.is_known());
    }

    /// What is being restored is waited for, however long the disk takes. The slot stays due.
    #[test]
    fn a_run_waits_for_the_models_of_the_user_and_starts_once_then() {
        let world = World::new("restored-slowly").with_hourly();
        world.clock.advance_millis(HOUR);
        let host = world.start_for_schedule();
        let (let_go, held) = std::sync::mpsc::channel::<()>();
        let slow = Job::<AutomationScope>::on(LaneName::Host, move || {
            held.recv().ok();
            Box::new(|_, _, _| None)
        });
        host.core.borrow_mut().submit(slow.within(&[])).unwrap();
        (0..200).for_each(|_| turn(&host));
        assert_eq!((world.engines.starts(), runs(&host)), (Vec::new(), Vec::new()), "nobody read the models yet");
        let_go.send(()).unwrap();
        drive(&host, "the run", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    /// A sign-in that cannot be read is no sign-in, and the run that fails for it says so, in the message of the
    /// system as well.
    #[test]
    fn a_run_that_fails_without_a_readable_sign_in_says_so() {
        let ways = [(&b"{ torn"[..], "没能完成：保存的登录信息读不出来，请重新登录"), (&b""[..], "没能完成")];
        for (at, (stored, words)) in ways.into_iter().enumerate() {
            let world = World::new(&format!("woken-signed-out-{at}")).with_hourly();
            let center = Center::with(NotificationPermission::Allowed);
            world.clock.advance_millis(HOUR);
            let host = world.start();
            if !stored.is_empty() {
                let root = DataRoot::new(std::env::temp_dir().join(&world.name)).unwrap();
                let layout = DataRootLayout { channel: BuildChannel::Dev, root };
                let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
                let auth = composition.layout.path(LayoutKey::Auth);
                let secret = codepuppy_contracts::storage::Confidentiality::OwnerOnly;
                codepuppy_storage::write_durable(auth, stored, secret, &crate::PlatformWriteHardening).unwrap();
            }
            host.notify_by(center.notices());
            let ends = ends_every_turn_as(&world, TurnOutcome::Failed);
            assert_eq!(woken(&world, &host), Woken::Done);
            drop(ends);
            assert_eq!(center.shown().iter().map(|told| told.body.as_str()).collect::<Vec<_>>(), [words]);
            host.shutdown(PATIENCE);
            drop(host);

            let host = world.start();
            let (_, mut rt) = open(&host);
            rest(&host);
            redraw(&mut rt);
            assert_eq!(drawn(&mut rt, "automation/run-0-result").as_deref(), Some(words));
            host.shutdown(PATIENCE);
        }
    }

    const NOT_STARTED: &str = "到点时引擎没有启动，这次没有运行";

    /// A6: whoever opens the application afterwards reads that a run was due, and why there was none.
    #[test]
    fn a_due_run_that_could_not_start_in_a_wake_is_on_record_with_its_reason() {
        let world = World::new("woken-in-vain").with_hourly();
        let center = Center::with(NotificationPermission::Allowed);
        world.clock.advance_millis(HOUR);
        let due = world.clock.now_utc();
        world.engines.go_offline(true);
        let host = world.start();
        host.notify_by(center.notices());
        let ends = ends_every_turn(&world);
        assert_eq!(woken(&world, &host), Woken::Done);
        drop(ends);
        host.shutdown(PATIENCE);
        drop(host);
        let told = center.shown();
        assert_eq!(told.iter().map(|told| told.body.as_str()).collect::<Vec<_>>(), [NOT_STARTED], "it is told once");

        world.engines.go_offline(false);
        world.clock.advance_millis(HOUR / 6);
        let host = world.start();
        host.notify_by(center.notices());
        let (_, mut rt) = open(&host);
        rest(&host);
        redraw(&mut rt);
        assert_eq!(drawn(&mut rt, "automation/run-0-result").as_deref(), Some(NOT_STARTED));
        assert!(!has(&mut rt, "automation/run-chat#0"), "there is no chat of it");
        let run = only_run(&host);
        assert!(run.phase.is_terminal() && run.slot <= due, "{run:?}");
        assert_eq!((world.inbox().counts(), center.shown().len()), ((0, 0, 0), 1));

        // The next slot runs as ever.
        let next = tasks(&host)[0].next_due.unwrap().epoch_millis() - world.clock.now_utc().epoch_millis();
        world.clock.advance_millis(u32::try_from(next).unwrap());
        drive(&host, "the next run", runs_now);
        assert_eq!((runs(&host).len(), world.inbox().counts()), (2, (1, 1, 1)));
    }

    /// The same where what a start restores does not come: nobody asked for an engine by then.
    #[test]
    fn a_due_run_that_waits_in_vain_for_a_slow_disk_is_on_record_too() {
        let world = World::new("restored-late").with_hourly();
        world.clock.advance_millis(HOUR);
        let host = world.start_for_schedule();
        let (let_go, held) = std::sync::mpsc::channel::<()>();
        let slow = Job::<AutomationScope>::on(LaneName::Host, move || {
            held.recv().ok();
            Box::new(|_, _, _| None)
        });
        host.core.borrow_mut().submit(slow.within(&[])).unwrap();
        (0..50).for_each(|_| turn(&host));
        assert_eq!(runs(&host), [], "it is on its way");
        world.pass(RETRY_AFTER);
        drive(&host, "the record", has_ended);
        let_go.send(()).unwrap();
        // It started late and in time all the same, so that is what is on record.
        drive(&host, "the run", runs_now);
        assert_eq!((only_run(&host).catch_up, world.inbox().counts()), (false, (1, 1, 1)));
    }

    /// An engine that starts at the second attempt is no failure anybody hears of.
    #[test]
    fn a_run_that_starts_at_the_second_attempt_is_the_only_one_on_record() {
        let world = World::new("second-attempt").with_hourly();
        let center = Center::with(NotificationPermission::Allowed);
        world.clock.advance_millis(HOUR);
        let host = world.start_for_schedule();
        host.notify_by(center.notices());
        world.engines.fail_next();
        drive(&host, "the first attempt", |_| world.engines.starts().len() == 1);
        rest(&host);
        assert!(has_ended(&host), "until then it is on record: {:?}", runs(&host));
        world.pass(RETRY_AFTER);
        drive(&host, "the run", runs_now);
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        rest(&host);
        assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
        assert_eq!((center.shown().len(), center.shown()[0].body.as_str()), (1, "已完成"));
    }

    /// A6: a system that does not start the application is no secret.
    #[test]
    fn a_registration_the_system_refuses_is_said_on_the_page() {
        for (refusal, words) in [
            (SystemFailure::NotPermitted, "系统不允许 Code Puppy 在后台启动，退出应用后不会到点运行"),
            (SystemFailure::Unknown, "没能让系统到点启动 Code Puppy，退出应用后不会到点运行"),
        ] {
            let world = World::new("jobs-refused").with_hourly();
            let jobs = Arc::new(Jobs::default());
            jobs.refuse(Some(refusal));
            let host = world.start();
            host.wake_by(jobs.wakes());
            let (_, mut rt) = open(&host);
            rest(&host);
            redraw(&mut rt);
            assert!(rt.elements().iter().any(|element| element.text.as_deref() == Some(words)), "{refusal:?}");
            // One that is paused is not due by itself, whatever the system does.
            press(&mut rt, PAUSE_KEY);
            rest(&host);
            jobs.refuse(None);
            press(&mut rt, PAUSE_KEY);
            rest(&host);
            assert!(!has(&mut rt, "automation/remark"));
            host.shutdown(PATIENCE);
        }
    }

    /// The table and the average say the same of a single run.
    #[test]
    fn the_time_one_run_took_is_the_same_wherever_it_is_said() {
        let world = World::new("took").with_hourly();
        let host = world.start();
        let (_, mut rt) = open(&host);
        rest(&host);
        press(&mut rt, "automation/run-now");
        drive(&host, "the run", runs_now);
        world.engines.inbox.finish(&only_run(&host), done());
        world.clock.advance_millis(5_600);
        drive(&host, "its end", has_ended);
        rest(&host);
        let took = drawn(&mut rt, "automation/run-0-time");
        assert_eq!((took.as_deref(), drawn(&mut rt, "automation/average").as_deref()), (Some("00:06"), Some("6 秒")));
    }

    const ASK: &str = "automation/ask-model";
    const UNCLEAR: &str = "饭点前检查一下部署";

    /// A window with a sentence that no phrase known here gives a time.
    fn unclear(host: &DesktopHost) -> (WindowId, Runtime<crate::WindowShell>) {
        let (window, mut rt) = open(host);
        rest(host);
        if !has(&mut rt, SENTENCE) {
            press(&mut rt, NEW_KEY);
        }
        type_into(&mut rt, SENTENCE, UNCLEAR);
        (window, rt)
    }

    /// Whether the page says `message` anywhere.
    fn reads(rt: &mut Runtime<crate::WindowShell>, words: &str) -> bool {
        redraw(rt);
        rt.elements().iter().any(|element| element.text.as_deref() == Some(words))
    }

    fn asked(world: &World) -> Vec<StagedPromptRef> {
        world.engines.inbox.asked.lock().unwrap().clone()
    }

    /// The model ends its turn on the question asked last.
    fn answers(world: &World, host: &DesktopHost, outcome: TurnOutcome) {
        let question = asked(world).last().unwrap().clone();
        world.engines.inbox.items.lock().unwrap().insert(question.message_id, Item::Finished(outcome));
        world.clock.advance_millis(1_100);
        rest(host);
    }

    fn done() -> TurnOutcome {
        let part = |id: &str| codepuppy_contracts::entities::PartId::new(id).unwrap();
        let message_id = MessageId::new("msg_answer").unwrap();
        TurnOutcome::Completed { report: PreviewResourceRef::RichBlock { message_id, part_id: part("text") } }
    }

    /// Nothing is left of what was asked: no session, no entry in the list of the engine, no run on record.
    fn nothing_is_left(world: &World, host: &DesktopHost) {
        let inbox = &world.engines.inbox;
        assert_eq!(*inbox.removed.lock().unwrap(), asked(world));
        assert_eq!(inbox.extension.known(), []);
        assert_eq!(inbox.unannounced.load(Ordering::SeqCst), 0, "asked before the engine knew that nobody attends it");
        assert_eq!(runs(host), []);
    }

    #[test]
    fn a_model_reads_a_sentence_no_phrase_here_fits_when_the_user_asks_for_it() {
        let world = World::new("model");
        let host = world.start();
        let (_, mut rt) = unclear(&host);
        rest(&host);
        assert!(reads(&mut rt, &said(Message::AutomationNoTimeSaid)));
        assert_eq!(asked(&world), [], "nobody asked for it");

        press(&mut rt, ASK);
        // Pressed again, it is the same question.
        press(&mut rt, ASK);
        rest(&host);
        assert!(reads(&mut rt, &said(Message::AutomationAskingModel)));
        assert_eq!(asked(&world).len(), 1);
        let prompt = world.engines.inbox.prompts.lock().unwrap()[0].clone();
        assert!(prompt.contains("你是一个定时任务解析器") && prompt.ends_with(UNCLEAR), "{prompt}");
        world.clock.advance_millis(60_000);
        rest(&host);
        assert!(reads(&mut rt, &said(Message::AutomationAskingModel)), "a model takes its time");

        world.engines.inbox.say(
            "```json\n{\"name\":\"检查部署\",\"schedule\":{\"kind\":\"cron\",\"expr\":\"30 11 * * *\"},\"prompt\":\"检查部署是否正常\"}\n```",
        );
        answers(&world, &host, done());
        assert!(!has(&mut rt, ASK) && reads(&mut rt, "已识别为 每天 11:30"));
        nothing_is_left(&world, &host);
        press(&mut rt, "automation/new-create");
        rest(&host);
        let task = tasks(&host).remove(0);
        assert_eq!((task.name.as_str(), task.prompt.as_str()), ("检查部署", "检查部署是否正常"));
        assert_eq!(task.schedule, ScheduleSpec::cron("30 11 * * *").unwrap());
    }

    /// The answer comes late. What the user chose while the model read stays, and it fills in the rest; what they
    /// had chosen before they asked is what they asked about.
    #[test]
    fn what_is_chosen_while_a_model_reads_stays_and_the_answer_fills_in_the_rest() {
        for (at, (before, meanwhile, plan)) in
            [(None, Some((15, 0)), "0 15 * * 1"), (Some((18, 0)), None, "30 11 * * 1")].into_iter().enumerate()
        {
            let world = World::new(&format!("model-late-{at}"));
            let host = world.start();
            let (window, mut rt) = unclear(&host);
            let new = || host.core.borrow().windows.get(&window).unwrap().parts.automation().new.clone().unwrap();
            let choose_clock = |rt: &mut Runtime<crate::WindowShell>, clock: Option<(u8, u8)>| {
                if let Some(at) = clock.and_then(|chosen| new().plan.clocks().iter().position(|clock| *clock == chosen))
                {
                    select(rt, "automation/clock", at);
                }
            };
            choose_clock(&mut rt, before);
            press(&mut rt, ASK);
            rest(&host);
            choose_clock(&mut rt, meanwhile);
            world.engines.inbox.say(
                "{\"name\":\"检查部署\",\"schedule\":{\"kind\":\"cron\",\"expr\":\"30 11 * * 1\"},\"prompt\":\"检查部署是否正常\"}",
            );
            answers(&world, &host, done());
            assert_eq!(new().plan.schedule(), Some(ScheduleSpec::cron(plan).unwrap()), "{at}");
            press(&mut rt, "automation/new-create");
            rest(&host);
            let task = tasks(&host).remove(0);
            assert_eq!((task.name.as_str(), task.schedule), ("检查部署", ScheduleSpec::cron(plan).unwrap()));
            host.shutdown(PATIENCE);
        }
    }

    /// Whatever goes wrong is said where the user asked, and they can ask again or choose by hand.
    #[test]
    fn a_model_that_makes_nothing_of_it_is_said_and_can_be_asked_again() {
        // What the model said, how it ended, the words for it and whether its end stayed unheard.
        let ways = [
            ("我不确定", done(), Message::AutomationModelSaysNothing, false),
            ("{\"error\":\"没有周期\"}", done(), Message::AutomationModelSaysNothing, false),
            (
                "{\"name\":\"\",\"schedule\":{\"kind\":\"cron\",\"expr\":\"0 9 * * *\"},\"prompt\":\"检查\"}",
                done(),
                Message::AutomationModelSaysNothing,
                false,
            ),
            (
                "{\"name\":\"检查\",\"schedule\":{\"kind\":\"interval\",\"everyMinutes\":0},\"prompt\":\"检查\"}",
                done(),
                Message::AutomationModelSaysNothing,
                false,
            ),
            ("", TurnOutcome::Failed, Message::AutomationModelUnavailable, false),
            ("", TurnOutcome::BlockedByModeration, Message::AutomationModelBlocked, false),
            ("", done(), Message::AutomationModelUnavailable, true),
        ];
        for (at, (answer, outcome, words, is_silent)) in ways.into_iter().enumerate() {
            let world = World::new(&format!("model-fails-{at}"));
            let host = world.start();
            let (_, mut rt) = unclear(&host);
            press(&mut rt, ASK);
            rest(&host);
            world.engines.inbox.say(answer);
            if is_silent {
                world.engines.inbox.unreachable.store(1, Ordering::SeqCst);
                world.clock.advance_millis(31_000);
                rest(&host);
                assert!(reads(&mut rt, &said(Message::AutomationAskingModel)), "one look says nothing yet");
                world.clock.advance_millis(31_000);
            }
            answers(&world, &host, outcome);
            world.engines.inbox.unreachable.store(0, Ordering::SeqCst);
            assert!(reads(&mut rt, &said(words)), "{at}: {answer}");
            assert!(has(&mut rt, ASK), "{at}: it can be asked again");
            nothing_is_left(&world, &host);
            press(&mut rt, ASK);
            rest(&host);
            assert_eq!(asked(&world).len(), 2, "{at}");
            host.shutdown(PATIENCE);
        }
    }

    #[test]
    fn no_engine_and_no_answer_are_said_and_a_lost_answer_is_looked_up() {
        let world = World::new("model-offline");
        let host = world.start();
        world.engines.go_offline(true);
        let (_, mut rt) = unclear(&host);
        press(&mut rt, ASK);
        rest(&host);
        assert!(reads(&mut rt, &said(Message::AutomationModelUnavailable)));
        assert!(has(&mut rt, ASK) && asked(&world).is_empty());
        world.engines.go_offline(false);
        world.engines.inbox.lose(Loss::Asked);
        press(&mut rt, ASK);
        rest(&host);
        world.engines.inbox.unreachable.store(0, Ordering::SeqCst);
        assert!(reads(&mut rt, &said(Message::AutomationAskingModel)));
        world.engines.inbox.say(
            "{\"name\":\"检查\",\"schedule\":{\"kind\":\"interval\",\"everyMinutes\":90},\"prompt\":\"检查部署\"}",
        );
        answers(&world, &host, done());
        assert!(!has(&mut rt, ASK) && !reads(&mut rt, &said(Message::AutomationModelUnavailable)));
        assert_eq!(asked(&world).len(), 1, "it is not asked twice");
        nothing_is_left(&world, &host);
    }

    #[test]
    fn doubt_131_paid_schedule_question_read_failure_keeps_chat_and_rereads_answer() {
        let world = World::new("model-read-retry-131");
        let host = world.start();
        let (window, mut rt) = unclear(&host);
        let plan = || {
            let core = host.core.borrow();
            core.windows.get(&window).unwrap().parts.automation().new.as_ref().and_then(|new| new.plan.schedule())
        };
        let unasked = plan();
        press(&mut rt, ASK);
        rest(&host);

        world.engines.inbox.say(
            "{\"name\":\"检查部署\",\"schedule\":{\"kind\":\"cron\",\"expr\":\"30 11 * * *\"},\"prompt\":\"检查部署是否正常\"}",
        );
        // Paid turn finished (`Completed`), and reading its answer fails once (`fail_report_reads = 1`).
        world.engines.inbox.fail_report_reads.store(1, Ordering::SeqCst);
        answers(&world, &host, done());
        let failed_on_first_read = reads(&mut rt, &said(Message::AutomationModelUnavailable));
        let before_read = (plan() == unasked, world.engines.inbox.removed.lock().unwrap().len());

        // Next 1s poll re-reads the completed answer, fills in the schedule, and only then removes the temporary chat.
        world.clock.advance_millis(1_100);
        rest(&host);
        let after_read = (plan(), world.engines.inbox.removed.lock().unwrap().len());

        let every_day = Some(ScheduleSpec::cron("30 11 * * *").unwrap());
        assert_eq!((failed_on_first_read, before_read, after_read), (false, (true, 0), (every_day, 1)));
        nothing_is_left(&world, &host);
        host.shutdown(PATIENCE);
    }

    /// Nobody waits any more: the model is stopped, and what it says is not used.
    #[test]
    fn a_question_ends_with_the_page_or_the_sentence_it_was_asked_for() {
        for way in ["leaves", "goes on writing", "closes"] {
            let world = World::new(&format!("model-{}", way.replace(' ', "-")));
            let host = world.start();
            let (window, mut rt) = unclear(&host);
            press(&mut rt, ASK);
            rest(&host);
            assert_eq!(asked(&world).len(), 1);
            match way {
                "leaves" => press(&mut rt, "automation/new-cancel"),
                "goes on writing" => type_into(&mut rt, SENTENCE, "，每天 10 点"),
                _ => host.close_window(window),
            }
            rest(&host);
            assert_eq!(*world.engines.inbox.cancelled.lock().unwrap(), asked(&world), "{way}: it was not stopped");
            nothing_is_left(&world, &host);
            if way == "goes on writing" {
                assert!(reads(&mut rt, "已识别为 每天 10:00"));
            }
            host.shutdown(PATIENCE);
        }
    }

    /// The switch at the foot of the list says what the system has, also when the user changes it there.
    #[test]
    fn starting_at_login_is_what_the_system_says_and_what_it_refuses_is_said() {
        let world = World::new("login");
        let host = world.start();
        let (window, mut rt) = open(&host);
        rest(&host);
        assert!(!has(&mut rt, LOGIN_KEY), "a program that lies in no application has none");
        let entry = Arc::new(Entry::default());
        host.start_at_login_by(Arc::clone(&entry) as Arc<dyn LoginItemPort>);
        let shown = || host.core.borrow().automation.login.as_ref().unwrap().shown();
        rest(&host);
        assert!(has(&mut rt, LOGIN_KEY) && !has(&mut rt, ALLOW_LOGIN_KEY));
        assert_eq!((shown(), entry.is()), (Some((false, false)), LoginItemState::Off));
        press(&mut rt, LOGIN_KEY);
        rest(&host);
        assert_eq!((shown(), entry.is()), (Some((true, false)), LoginItemState::On));

        entry.refuses(true);
        press(&mut rt, LOGIN_KEY);
        rest(&host);
        assert_eq!((shown(), entry.is()), (Some((true, false)), LoginItemState::On), "it stays as it is");
        assert!(host.job_error(window).is_some());
        assert_eq!(
            said(crate::bindings::status::window_error(&host.job_error(window).unwrap())),
            said(Message::AutomationLoginNotOff)
        );
        entry.refuses(false);
        press(&mut rt, LOGIN_KEY);
        rest(&host);
        assert_eq!((shown(), entry.is()), (Some((false, false)), LoginItemState::Off));

        // Switched on in the settings of the system, which the page finds out by itself. No page, no question.
        entry.becomes(LoginItemState::On);
        world.clock.advance_millis(11_000);
        rest(&host);
        assert_eq!(shown(), Some((true, false)));
        press(&mut rt, Surface::Conversation.tab_key());
        let asked = entry.asked();
        world.clock.advance_millis(60_000);
        rest(&host);
        assert_eq!(entry.asked(), asked, "nobody sees it");
    }

    #[test]
    fn one_the_user_has_to_allow_first_leads_to_where_that_is_done() {
        let world = World::new("login-allowed");
        let host = world.start();
        let entry = Arc::new(Entry::default());
        entry.is_guarded();
        host.start_at_login_by(Arc::clone(&entry) as Arc<dyn LoginItemPort>);
        let (_, mut rt) = open(&host);
        rest(&host);
        press(&mut rt, LOGIN_KEY);
        rest(&host);
        assert!(has(&mut rt, "app/automations-login-waits"));
        press(&mut rt, ALLOW_LOGIN_KEY);
        rest(&host);
        assert_eq!(entry.opened(), 1);
        entry.becomes(LoginItemState::On);
        world.clock.advance_millis(11_000);
        rest(&host);
        assert!(has(&mut rt, LOGIN_KEY) && !has(&mut rt, ALLOW_LOGIN_KEY), "it is allowed now");
    }

    /// Clears the data as the settings page does, and what the system still has when that is over.
    fn cleared(world: &World, jobs: &Arc<Jobs>) -> (ClearPhase, Vec<WakeTimes>, Option<HostError>) {
        let host = world.start();
        host.wake_by(jobs.wakes());
        let (window, _rt) = open(&host);
        rest(&host);
        assert_eq!(jobs.times(), each_hour());
        host.clear_as_asked(window, ClearLevel::Data).unwrap();
        let deadline = Instant::now() + PATIENCE;
        // Nobody looks at the schedule again before the process ends.
        while !matches!(host.clear_phase(), ClearPhase::Completed { .. } | ClearPhase::Aborted { .. }) {
            assert!(Instant::now() < deadline, "the clear hangs: {:?}", host.clear_phase());
            host.poll_background();
            std::thread::sleep(Duration::from_millis(1));
        }
        (host.clear_phase(), jobs.times(), host.job_error(window))
    }

    /// A7: what is cleared is not started again and again by the system.
    #[test]
    fn a_data_clear_is_over_once_the_system_has_no_job_any_more() {
        let world = World::new("cleared-jobs").with_hourly();
        let (ended, times, error) = cleared(&world, &Arc::new(Jobs::default()));
        assert!(matches!(ended, ClearPhase::Completed { .. }), "{ended:?}");
        assert_eq!((times, error), (Vec::new(), None));
    }

    #[test]
    fn a_job_the_system_keeps_is_named_by_the_clear() {
        let world = World::new("cleared-in-vain").with_hourly();
        let jobs = Arc::new(Jobs::default());
        jobs.keep(true);
        let (ended, times, error) = cleared(&world, &jobs);
        assert!(matches!(ended, ClearPhase::Aborted { .. }), "{ended:?}");
        assert_eq!(times, each_hour());
        assert_eq!(error, Some(HostError::ClearStayed(ClearLeftBehind { wakes: true, ..ClearLeftBehind::default() })));
    }

    #[test]
    fn a_wake_gives_up_when_nothing_starts_and_the_next_one_makes_up_for_it() {
        let world = World::new("woken-offline");
        let made_up_for = AutomationTask { catch_up: CatchUpPolicy::RunOnceOnWake, ..world.hourly() };
        world.start().upsert_automation(made_up_for).unwrap();
        world.clock.advance_millis(HOUR);
        let host = world.start();
        world.engines.go_offline(true);
        let ends = ends_every_turn(&world);
        let began = world.clock.now_utc().epoch_millis();
        assert_eq!(woken(&world, &host), Woken::Done);
        let stayed = Duration::from_millis((world.clock.now_utc().epoch_millis() - began).unsigned_abs());
        assert!(stayed >= GIVES_UP_AFTER && stayed < 2 * GIVES_UP_AFTER, "it stayed {stayed:?}");
        assert!(world.engines.starts().len() > 1, "it tried once only");
        assert_eq!(only_run(&host).phase, RunPhase::Failed { reason: RunFailureReason::NotStarted });
        world.engines.go_offline(false);
        host.shutdown(PATIENCE);
        drop(host);
        let host = world.start();
        assert_eq!(woken(&world, &host), Woken::Done);
        drop(ends);
        assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() }, "it was still due");
    }

    /// Another process of the application starts for `mode` on the data root of `world`, and what became of
    /// it.
    fn starts_again(world: &World, mode: crate::LaunchMode) -> std::thread::JoinHandle<bool> {
        let data_root = Some(std::env::temp_dir().join(&world.name));
        let options = crate::LaunchOptions { mode, data_root, workspace: None, deep_links: Vec::new() };
        std::thread::spawn(move || {
            matches!(crate::claim_data_root(&options), Ok(codepuppy_platform::InstanceClaim::HandedOver))
        })
    }

    #[test]
    fn whoever_opens_the_application_during_a_wake_gets_the_window_of_that_process() {
        let world = World::new("woken-opened").with_hourly();
        world.clock.advance_millis(HOUR);
        let host = world.start();
        world.engines.hold(true);
        let (wake, opened) = (starts_again(&world, crate::LaunchMode::Wake), Arc::new(AtomicBool::new(false)));
        let user = std::thread::spawn({
            let name = world.name.clone();
            let opened = opened.clone();
            move || {
                assert!(wake.join().unwrap(), "another wake of the system goes to the process that runs");
                opened.store(true, Ordering::SeqCst);
                let options = crate::LaunchOptions {
                    mode: crate::LaunchMode::Window,
                    data_root: Some(std::env::temp_dir().join(name)),
                    workspace: None,
                    deep_links: vec![String::from("codepuppy://settings?section=memory")],
                };
                matches!(crate::claim_data_root(&options), Ok(codepuppy_platform::InstanceClaim::HandedOver))
            }
        });
        assert_eq!(host.run_woken(), Woken::WindowAsked);
        assert!(opened.load(Ordering::SeqCst), "a wake asks for no window");
        assert!(host.core.borrow().windows.ids().is_empty());
        world.engines.hold(false);

        let mut rt = host.open_window(Surface::Automations).headless((960.0, 900.0), Env::new(false, 2.0));
        let window = host.open_windows()[0].window();
        let deadline = Instant::now() + PATIENCE;
        while host.window(window).unwrap().surface != Surface::Settings || !runs_now(&host) {
            assert!(Instant::now() < deadline, "the link or the run was lost: {:?}", runs(&host));
            rt.frame(1.0 / 60.0);
            host.schedule_l2_restore();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(user.join().unwrap(), "whoever started it hears that it was taken");
        assert_eq!(world.inbox().counts(), (1, 1, 1), "one host, one run");
    }

    #[test]
    fn a_wake_that_reaches_an_open_window_runs_what_is_due_and_brings_nothing_forward() {
        let world = World::new("woken-running").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        rest(&host);
        // The computer slept; nobody looked since.
        world.clock.sleep_millis(HOUR);
        let wake = starts_again(&world, crate::LaunchMode::Wake);
        let deadline = Instant::now() + PATIENCE;
        while !wake.is_finished() || !runs_now(&host) {
            assert!(Instant::now() < deadline, "the wake got lost");
            rt.frame(1.0 / 60.0);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(wake.join().unwrap());
        assert_eq!((host.open_windows().len(), host.window(window).unwrap().surface), (1, Surface::Automations));
        assert_eq!(host.job_error(window), None);
    }

    fn has(rt: &mut Runtime<crate::WindowShell>, key: &str) -> bool {
        redraw(rt);
        rt.find(key).is_some()
    }

    // ── one engine for the runs and the conversations ───────────────────────────────────────

    fn session(id: &str) -> SessionId {
        SessionId::new(id).unwrap()
    }

    /// A chat of the user whose turn runs, on the engine that runs or on one that starts for it.
    fn chat_turn(host: &DesktopHost, id: &str) -> (Arc<LazyEngine>, EngineGeneration) {
        let engine = host.core.borrow().server.engine().cloned().unwrap();
        let owner = LeaseOwner::Session { id: session(id) };
        let held = engine.request_blocking(owner, EngineDemand::user("conversation.send")).unwrap();
        let generation = held.ports().generation;
        engine.turn_started_in(&session(id), generation);
        engine.give_back(held);
        (engine, generation)
    }

    /// An engine reads the services of the user as it starts. One that worked while they changed is replaced
    /// once it does not, whoever comes first then.
    #[test]
    fn the_first_run_after_the_work_of_an_engine_has_the_services_as_they_are_now() {
        let world = World::new("other-services").with_hourly();
        let host = world.start();
        let (window, _rt) = open(&host);
        let (engine, generation) = chat_turn(&host, "ses_chat");
        host.edit_custom_providers(CustomProviderEdit::Add(CustomProviderEntryV1 {
            provider_id: ProviderId::new("lab").unwrap(),
            display_name: String::from("Lab"),
            protocol: ProviderProtocol::OpenAiCompatible,
            base_url: String::from("https://lab.example.test/v1"),
            models: vec![CustomModelEntryV1 { id: ModelId::new("lab-1").unwrap(), image_input: false }],
            enabled: true,
            has_credential: false,
        }))
        .unwrap();
        engine.turn_ended_in(&session("ses_chat"), generation);
        assert!(engine.is_running(EnginePurpose::Interactive), "nobody has asked for another one");
        host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
        drive(&host, "the run", runs_now);
        assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)));
    }

    #[test]
    fn a_run_and_a_chat_share_one_engine_that_stops_once_neither_needs_it() {
        for chat_first in [true, false] {
            let world = World::new(if chat_first { "shared-chat-first" } else { "shared-run-first" }).with_hourly();
            let host = world.start_for_schedule();
            let turn = chat_first.then(|| chat_turn(&host, "ses_chat"));
            world.clock.advance_millis(HOUR);
            drive(&host, "the run", runs_now);
            let (engine, generation) = turn.unwrap_or_else(|| chat_turn(&host, "ses_chat"));
            assert_eq!(world.engines.starts(), [EnginePurpose::Interactive], "chat first: {chat_first}");
            assert_eq!(engine.running_generation(), Some(generation));

            // Each keeps the engine for as long as it works, whichever ends first.
            let end_run = || {
                world.inbox().finish(&only_run(&host), completed());
                world.pass(FOLLOW_EVERY);
                drive(&host, "the end", has_ended);
            };
            let end_chat = || engine.turn_ended_in(&session("ses_chat"), generation);
            let ends: [&dyn Fn(); 2] = if chat_first { [&end_run, &end_chat] } else { [&end_chat, &end_run] };
            for (index, end) in ends.into_iter().enumerate() {
                assert_eq!(world.engines.stops(), 0, "one of them still works: {index}");
                end();
                rest(&host);
                world.clock.advance_millis(HOUR / 4);
                rest(&host);
            }
            assert_eq!((world.engines.stops(), world.engines.starts().len()), (1, 1), "nothing needs it any more");
            assert_eq!(world.inbox().counts(), (1, 1, 1));
        }
    }

    #[test]
    fn what_a_run_does_and_asks_for_reaches_no_window_while_a_chat_beside_it_is_asked_as_ever() {
        let workspace = Some(Path::new(env!("CARGO_MANIFEST_DIR")));
        let world = World { workspace, ..World::new("shared-approvals") }.with_hourly();
        let host = world.start();
        let (window, _rt) = open(&host);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        rest(&host);
        let run = only_run(&host).staged.session_id;
        chat_turn(&host, "ses_chat");
        // Each of them has a subagent, and one of the run has another.
        world.inbox().works_for.lock().unwrap().extend([
            (session("ses_run_child"), run.clone()),
            (session("ses_run_grandchild"), session("ses_run_child")),
            (session("ses_chat_child"), session("ses_chat")),
        ]);
        world.inbox().starts_turn(&run);
        for (index, asks) in
            [run.as_str(), "ses_run_child", "ses_chat", "ses_run_grandchild", "ses_chat_child"].iter().enumerate()
        {
            world.inbox().ask(&host, &session(asks), &format!("per_{index}"));
        }
        rest(&host);
        let asked = || -> Vec<String> {
            let core = host.core.borrow();
            let pending = core.approvals.view().pending.iter();
            let mut asked: Vec<String> = pending.map(|pending| pending.session.as_str().to_owned()).collect();
            asked.sort();
            asked
        };
        assert_eq!(asked(), ["ses_chat", "ses_chat_child"], "nobody attends the run, nor what works for it");
        assert!(
            host.core.borrow().conversation.snapshot().timeline(&run).is_none(),
            "a run is looked up, never followed"
        );
        assert_eq!(host.job_error(window), None);

        // Once the run has ended, whoever goes on in its session is asked like in any other.
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        rest(&host);
        world.inbox().ask(&host, &run, "per_later");
        rest(&host);
        assert_eq!(asked().len(), 3);
    }

    // ── nobody attends a run ────────────────────────────────────────────────────────────────

    /// The sessions the extension goes by now.
    fn unattended(world: &World) -> Vec<String> {
        world.inbox().extension.known().into_iter().map(|listed| listed.session_id).collect()
    }

    #[test]
    fn a_run_is_known_as_unattended_before_its_turn_starts_and_no_longer_once_it_ended() {
        let world = World::new("unattended").with_hourly();
        let host = world.start_for_schedule();
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        let run = only_run(&host);
        let listed = UnattendedSession {
            session_id: run.staged.session_id.as_str().to_owned(),
            agent: Some(String::from("build")),
            prompt_id: run.staged.message_id.as_str().to_owned(),
        };
        assert_eq!(world.inbox().extension.known(), [listed]);
        assert_eq!(world.inbox().counts(), (1, 1, 1));

        // The same engine hears it once, however often the run is looked up.
        rest(&host);
        let told = world.inbox().extension.told();
        for _ in 0..3 {
            world.pass(FOLLOW_EVERY);
            rest(&host);
        }
        assert_eq!(world.inbox().extension.told(), told);

        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        assert_eq!(unattended(&world), [""; 0], "whoever goes on in that session is asked again");
    }

    #[test]
    fn an_engine_that_takes_the_place_of_a_lost_one_is_told_of_the_run_that_goes_on() {
        let world = World::new("unattended-lost").with_hourly();
        let host = world.start_for_schedule();
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        rest(&host);
        let run = only_run(&host);
        world.engines.crash();
        world.pass(FOLLOW_EVERY);
        drive(&host, "the next engine", |_| world.engines.starts().len() == 2);
        rest(&host);
        assert_eq!(unattended(&world), [run.staged.session_id.as_str()]);
        assert_eq!((only_run(&host).run_id, world.inbox().counts()), (run.run_id, (1, 1, 1)));
    }

    #[test]
    fn a_run_is_not_started_on_an_engine_that_does_not_confirm_that_nobody_attends_it() {
        for refusal in [UnattendedDelivery::Unanswered, UnattendedDelivery::NotDelivered] {
            let world = World::new(&format!("unattended-{refusal:?}")).with_hourly();
            let host = world.start();
            let (window, _rt) = open(&host);
            world.inbox().extension.answers.lock().unwrap().push_back(refusal);
            world.clock.advance_millis(HOUR);
            drive(&host, "the refusal", |host| host.job_error(window).is_some());
            rest(&host);
            let not_ready = RunPhase::Failed { reason: RunFailureReason::NotReady };
            assert_eq!((only_run(&host).phase, world.inbox().counts()), (not_ready, (0, 0, 0)));

            world.pass(RETRY_AFTER);
            drive(&host, "the run", runs_now);
            assert_eq!((runs(&host).len(), world.inbox().counts()), (1, (1, 1, 1)), "the slot was still due");
        }
    }

    #[test]
    fn a_staged_run_waits_for_the_next_engine_to_know_it_and_starts_there_once() {
        let world = World::new("unattended-staged").with_hourly();
        let host = world.start_for_schedule();
        world.inbox().lose(Loss::StageReceipt);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", |host| !runs(host).is_empty());
        rest(&host);
        world.engines.crash();
        world.inbox().unreachable.store(0, Ordering::SeqCst);
        world.inbox().extension.answers.lock().unwrap().push_back(UnattendedDelivery::Unanswered);
        world.pass(FOLLOW_EVERY);
        drive(&host, "the next engine", |_| world.inbox().extension.answers.lock().unwrap().is_empty());
        rest(&host);
        assert_eq!((only_run(&host).phase, world.inbox().counts()), (RunPhase::Staged, (1, 0, 0)));

        world.pass(FOLLOW_EVERY);
        drive(&host, "the turn", runs_now);
        assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)));
    }

    /// Nobody said what became of the start of a run. The user looks at it again as often as they want: it stays that
    /// run and begins once at most, and as soon as somebody answers for it the page says how it ended.
    #[test]
    fn a_run_nobody_answered_for_is_looked_at_again_and_is_never_run_a_second_time() {
        let world = World::new("looked-at").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        world.inbox().lose(Loss::StageReceipt);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run on record", |host| !runs(host).is_empty());
        rest(&host);
        press(&mut rt, "automation/result#0");
        assert!(reads(&mut rt, "停在「提交任务」，还没确认这次运行的结局，不会自动重新运行。"));
        let look = |rt: &mut Runtime<crate::WindowShell>| {
            press(rt, "automation/run-look");
            rest(&host);
            redraw(rt);
        };
        look(&mut rt);
        assert_eq!((has_ended(&host), host.job_error(window)), (false, None));
        assert!(reads(&mut rt, "已重新查看原运行，仍没读到最终结果，不会判定为失败，也没有发起新的运行。"));

        // The engine answers again. It is asked at once, and not when its turn would come.
        world.inbox().unreachable.store(0, Ordering::SeqCst);
        look(&mut rt);
        drive(&host, "the turn", runs_now);
        assert_eq!((runs(&host).len(), world.inbox().counts()), (1, (1, 1, 1)));
        let run = only_run(&host);
        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        rest(&host);
        redraw(&mut rt);
        assert!(reads(&mut rt, "已重新查看原运行：已完成，没有发起新的运行。"));
        assert!(rt.find("automation/run-look").is_none(), "it is known now");
        assert!(rt.find("automation/run-read").is_some(), "the chat of this stand-in cannot be read, and it says so");
        assert_eq!((runs(&host).len(), world.inbox().counts()), (1, (1, 1, 1)));

        // Another run from here is another one, and this stays what it is.
        press(&mut rt, "automation/run-more");
        press(&mut rt, &codepuppy_ui::components::menu_item_key("automation/run-more", 0));
        drive(&host, "another run", |host| runs(host).len() == 2);
        redraw(&mut rt);
        assert!(reads(&mut rt, "已发起新的运行，这条记录保持不变。"));
        assert!(reads(&mut rt, "已重新查看原运行：已完成，没有发起新的运行。"));
    }

    /// A window shows the first task when the one it had is gone. What was pressed before it drew that is
    /// about the one that was there.
    #[test]
    fn a_task_another_window_deleted_does_not_take_the_next_one_with_it() {
        let world = World::new("deleted-elsewhere").with_hourly();
        let host = world.start();
        let (first, mut rt) = open(&host);
        let task = AutomationTask {
            id: AutomationId::new("other").unwrap(),
            ..host.automation_snapshot().unwrap().tasks[0].clone()
        };
        host.upsert_automation(task.clone()).unwrap();
        let (second, mut other) = open(&host);
        for window in [first, second] {
            host.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(task.id.clone()));
        }
        press(&mut other, "automation/more");
        let (x, y) = other.find(&codepuppy_ui::components::menu_item_key("automation/more", 0)).unwrap();

        choose(&mut rt, "automation/more", 0);
        rest(&host);
        other.pointer_down(x, y);
        other.pointer_up(x, y);
        redraw(&mut other);
        rest(&host);
        let left: Vec<_> = host.automation_snapshot().unwrap().tasks.into_iter().map(|task| task.id).collect();
        assert_eq!((left, host.job_error(first)), (vec![hourly()], None));
        assert!(host.job_error(second).is_some(), "it was gone");
    }

    type Change = fn(&Engines);

    /// What the user changes while an engine works, which that engine goes on without: they take a folder back,
    /// or replace or remove a key or a service.
    const CHANGES: [(&str, Change); 2] =
        [("taken-back", |engines| engines.folder_taken_back()), ("other-keys", Engines::keys_changed)];

    /// The chat goes on with what it began with. The run does not begin beside it, and its page says why.
    #[test]
    fn a_run_waits_for_the_engine_that_has_what_the_user_changed_and_its_page_says_so() {
        for (name, change) in CHANGES {
            for by_hand in [false, true] {
                waits_for_the_engine_that_has_it(name, change, by_hand);
            }
        }
    }

    /// Nobody was given that one yet, so the start goes on with another, and what waited for it goes out once.
    #[test]
    fn an_engine_that_lacks_what_the_user_changed_as_it_started_is_given_to_nobody() {
        for (name, change) in CHANGES {
            let world = World::new(&format!("{name}-starting")).with_hourly();
            let host = world.start_for_schedule();
            world.engines.hold(true);
            world.clock.advance_millis(HOUR);
            drive(&host, "the start", |_| !world.engines.starts().is_empty());
            change(&world.engines);
            world.engines.hold(false);
            drive(&host, "the run", runs_now);
            assert_eq!((world.engines.starts().len(), world.engines.stops()), (2, 1), "{name}");
            assert_eq!(world.inbox().counts(), (1, 1, 1), "{name}");
        }
    }

    /// Gives the hourly task a project, and does `once` as that is made ready for its first run.
    fn while_it_is_made_ready(host: &DesktopHost, once: impl FnOnce() + Send + 'static) {
        let project = CanonicalDirectory::new(env!("CARGO_MANIFEST_DIR")).unwrap();
        let edit = TaskEdit { project: Some(project), ..TaskEdit::default() };
        let mut core = host.core.borrow_mut();
        core.automation_inline(|host, ids, clock| host.update(&hourly(), edit, ids, clock)).unwrap();
        let once = Mutex::new(Some(once));
        let engine = core.server.engine().cloned().unwrap();
        engine.prepare_folders_with(move |_| {
            let once = once.lock().unwrap().take();
            once.into_iter().for_each(|once| once());
        });
    }

    /// Making the project of a run ready takes a while, and the user saves another key meanwhile. The engine without it is
    /// handed nothing any more: the run waits, for as long as that one works for a chat, and goes to the next one, once.
    #[test]
    fn a_run_goes_to_no_engine_that_lacks_the_key_saved_while_it_was_made_ready() {
        let ways = || [false, true].into_iter().flat_map(|by_hand| [false, true].map(|chats| (by_hand, chats)));
        let seen = ways().map(|(by_hand, chats)| {
            let world = World::new(&format!("key-while-ready-{by_hand}-{chats}")).with_hourly();
            let host = world.start();
            let (window, _rt) = open(&host);
            let (engine, generation) = chat_turn(&host, "ses_chat");
            let (engines, lacks_it) = (Arc::clone(&world.engines), Arc::new(AtomicU64::new(0)));
            let last = Arc::clone(&lacks_it);
            while_it_is_made_ready(&host, move || {
                engines.keys_changed();
                last.store(engines.inbox.running.load(Ordering::SeqCst), Ordering::SeqCst);
            });
            let chat_ends = || engine.turn_ended_in(&session("ses_chat"), generation);
            if !chats {
                chat_ends();
            }
            if by_hand {
                host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
            } else {
                world.clock.advance_millis(HOUR);
            }
            drive(&host, "the other key", |_| lacks_it.load(Ordering::SeqCst) > 0);
            // Whether it had the key, of every engine the run was handed to or told to begin on until now.
            let had_it = || {
                for _ in 0..3 {
                    world.pass(FOLLOW_EVERY);
                    rest(&host);
                }
                let went_to = world.inbox().went_to.lock().unwrap();
                went_to.iter().map(|engine| *engine > lacks_it.load(Ordering::SeqCst)).collect::<Vec<_>>()
            };
            let beside = chats.then(|| (had_it(), only_run(&host).phase.is_waiting()));
            chat_ends();
            ((by_hand, chats), beside, had_it(), (runs_now(&host), world.inbox().counts(), host.job_error(window)))
        });
        let ought = |way: (bool, bool)| {
            let beside = way.1.then_some((Vec::new(), true));
            (way, beside, vec![true, true], (true, (1, 1, 1), None))
        };
        assert_eq!(seen.collect::<Vec<_>>(), ways().map(ought).collect::<Vec<_>>());
    }

    /// Whatever the user changes counts for every start of the model that comes after it: the first time a run is told to
    /// begin, and once more where the first time did not arrive. The run is owed then, for as long as the engine
    /// without the change works for a chat, and begins on the next one, once.
    #[test]
    fn a_run_is_told_to_begin_on_no_engine_that_lacks_what_the_user_changed_before_that() {
        // It is staged with the first project that is opened, the next is asked for and the last told to begin.
        let gaps = || [Some(1), Some(2), Some(3), None];
        for (name, change) in CHANGES {
            let seen = gaps().map(|opens| {
                let world = World::new(&format!("{name}-begins-{opens:?}")).with_hourly();
                let host = world.start();
                let (window, _rt) = open(&host);
                let (engine, generation) = chat_turn(&host, "ses_chat");
                while_it_is_made_ready(&host, || ());
                let (engines, went_before) = (Arc::clone(&world.engines), Arc::new(Mutex::new(None)));
                let before = Arc::clone(&went_before);
                let meanwhile: Meanwhile = Box::new(move || {
                    change(&engines);
                    *before.lock().unwrap() = Some(engines.inbox.went_to.lock().unwrap().len());
                });
                match opens {
                    Some(more) => *world.inbox().as_it_opens.lock().unwrap() = Some((more, meanwhile)),
                    None => *world.inbox().as_it_begins.lock().unwrap() = Some(meanwhile),
                }
                host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
                let went_after = || {
                    for _ in 0..3 {
                        rest(&host);
                        world.pass(FOLLOW_EVERY);
                    }
                    rest(&host);
                    let before = went_before.lock().unwrap().expect("nothing was changed");
                    world.inbox().went_to.lock().unwrap().split_off(before)
                };
                drive(&host, "the change", |_| went_before.lock().unwrap().is_some());
                let beside = went_after();
                engine.turn_ended_in(&session("ses_chat"), generation);
                let next = went_after().iter().all(|engine| *engine > generation.get());
                let (_, _, begun) = world.inbox().counts();
                (opens, beside, next, begun, runs_now(&host), host.job_error(window))
            });
            assert_eq!(seen, gaps().map(|opens| (opens, vec![], true, 1, true, None)), "{name}");
        }
    }

    /// The same of a question, which is asked again once the engine without the change has ended.
    #[test]
    fn a_question_goes_to_no_engine_that_lacks_what_the_user_changed_before_that() {
        for (name, change) in CHANGES {
            let world = World::new(&format!("{name}-question"));
            let host = world.start();
            let (window, mut rt) = unclear(&host);
            open_folder(&host, window, &format!("cp-automation-question-{name}"));
            let (engine, generation) = chat_turn(&host, "ses_chat");
            let engines = Arc::clone(&world.engines);
            let meanwhile: Meanwhile = Box::new(move || change(&engines));
            *world.inbox().as_it_opens.lock().unwrap() = Some((1, meanwhile));
            press(&mut rt, ASK);
            rest(&host);
            assert!(world.inbox().as_it_opens.lock().unwrap().is_none(), "nothing was changed");
            assert_eq!(asked(&world), [], "{name}");
            assert!(reads(&mut rt, &said(Message::AutomationModelUnavailable)), "{name}");
            engine.turn_ended_in(&session("ses_chat"), generation);
            press(&mut rt, ASK);
            rest(&host);
            let went_to = world.inbox().went_to.lock().unwrap().clone();
            assert!(went_to.len() == 1 && went_to[0] > generation.get(), "{name}: {went_to:?}");
        }
    }

    /// The account goes while the project of its run is made ready. The run is still of that account: nothing goes out for
    /// the next one, and it begins once its own is back.
    #[test]
    fn a_run_whose_account_goes_while_it_is_made_ready_waits_for_that_account() {
        let world = World::new("account-while-ready").with_hourly();
        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        let (begun, begins) = std::sync::mpsc::channel();
        let (go_on, goes_on) = std::sync::mpsc::channel::<()>();
        while_it_is_made_ready(&host, move || {
            begun.send(()).unwrap();
            goes_on.recv_timeout(PATIENCE).unwrap();
        });
        host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
        drive(&host, "the project", |_| begins.try_recv().is_ok());
        switch_account_now(&host, Some("acct_b"));
        go_on.send(()).unwrap();
        rest(&host);
        assert_eq!((world.inbox().counts(), only_run(&host).phase), ((0, 0, 0), RunPhase::Queued));
        switch_account_now(&host, Some("acct_a"));
        drive(&host, "the run", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    fn waits_for_the_engine_that_has_it(name: &str, change: Change, by_hand: bool) {
        let world = World::new(&format!("{name}-{by_hand}")).with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        let (engine, generation) = chat_turn(&host, "ses_chat");
        change(&world.engines);
        if by_hand {
            host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
        } else {
            world.clock.advance_millis(HOUR);
        }
        drive(&host, "the run on record", |host| !runs(host).is_empty());
        for _ in 0..3 {
            world.pass(FOLLOW_EVERY);
            rest(&host);
        }
        assert_eq!((only_run(&host).phase, world.inbox().counts()), (RunPhase::WaitsForEngine, (0, 0, 0)));
        assert_eq!((engine.running_generation(), host.job_error(window)), (Some(generation), None));
        assert!(reads(&mut rt, &said(Message::AutomationRunWaits)));
        assert_eq!(drawn(&mut rt, "automation/state").as_deref(), Some("等待运行"));
        assert_eq!(drawn(&mut rt, "automation/run-0-time").as_deref(), Some(""), "it has not begun");

        engine.turn_ended_in(&session("ses_chat"), generation);
        world.pass(FOLLOW_EVERY);
        drive(&host, "the run", runs_now);
        assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)));
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        assert!(reads(&mut rt, &said(Message::AutomationRunWaited)));
        assert_ne!(drawn(&mut rt, "automation/run-0-time").as_deref(), Some(""));
    }

    /// One that is stopped before anybody was asked to begin it has no chat to open and took no time.
    #[test]
    fn a_run_that_is_stopped_while_it_waits_never_began() {
        let world = World::new("taken-back-stopped").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        let (engine, generation) = chat_turn(&host, "ses_chat");
        world.engines.folder_taken_back();
        world.clock.advance_millis(HOUR);
        drive(&host, "the run on record", |host| !runs(host).is_empty());
        rest(&host);
        press(&mut rt, "automation/stop-run");
        drive(&host, "the end", has_ended);
        engine.turn_ended_in(&session("ses_chat"), generation);
        world.pass(FOLLOW_EVERY);
        rest(&host);
        assert_eq!((only_run(&host).phase, world.inbox().counts()), (RunPhase::Cancelled, (0, 0, 0)));
        let core = host.core.borrow();
        let settings = core.settings.shared_snapshot();
        let page = core.automation_props(core.windows.get(&window).unwrap(), &settings).page;
        let feature_automation::PageView::Task(shown) = page else { panic!("{page:?}") };
        let run = &shown.runs.rows[0];
        assert_eq!((run.has_chat, run.time.as_str(), shown.remark.as_ref()), (false, "", None));
    }

    /// Nobody can say whether the prompt arrived, so no page says that the run goes on. It never did: it has no chat
    /// to open and took no time, however it ended.
    #[test]
    fn a_run_that_never_arrived_is_not_said_to_run_and_has_no_chat() {
        let world = World::new("never-arrived").with_hourly();
        let host = world.start();
        let project = Some(CanonicalDirectory::new("/work/reports").unwrap());
        let edit = TaskEdit { project, ..TaskEdit::default() };
        host.core.borrow_mut().automation_inline(|host, ids, clock| host.update(&hourly(), edit, ids, clock)).unwrap();
        let (window, mut rt) = open(&host);
        world.inbox().lose(Loss::Stage);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run on record", |host| !runs(host).is_empty());
        rest(&host);
        world.clock.advance_millis(60_000);
        assert_eq!(only_run(&host).phase, RunPhase::PendingStage);
        for key in ["automation/state", "automation/run-0-status"] {
            assert_eq!(drawn(&mut rt, key).as_deref(), Some("待确认"), "{key}");
        }
        assert_eq!(drawn(&mut rt, "automation/run-0-time").as_deref(), Some(""), "nobody saw it at work");

        press(&mut rt, "automation/stop-run");
        world.inbox().unreachable.store(0, Ordering::SeqCst);
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        assert_eq!(world.inbox().counts(), (1, 0, 0));
        let core = host.core.borrow();
        let settings = core.settings.shared_snapshot();
        let page = core.automation_props(core.windows.get(&window).unwrap(), &settings).page;
        let feature_automation::PageView::Task(shown) = page else { panic!("{page:?}") };
        let run = &shown.runs.rows[0];
        assert_eq!((run.has_chat, run.time.as_str()), (false, ""), "{:?}", only_run(&host));
    }

    /// Each state of an automation is told apart from the others, in every window and in the count alike.
    #[test]
    fn every_window_says_the_same_of_each_state() {
        use codepuppy_automation::runner::{AutomationsDocument, TaskEntry};
        use codepuppy_automation::{CloudOwner, CloudPass, CloudPlace};
        use codepuppy_contracts::entities::{AutomationRunId, SessionId};
        use codepuppy_ui::components::Status;

        let world = World::new("states");
        let now = world.clock.now_utc();
        let ago = |minutes: i64| UtcTimestamp::from_epoch_millis(now.epoch_millis() - 60_000 * minutes);
        let failed = || RunPhase::Failed { reason: RunFailureReason::TurnFailed };
        let running = RunPhase::Running { session_id: SessionId::new("ses_running").unwrap(), turn_id: None };
        let cases = [
            ("paused", Some(failed()), None, (Status::Idle, "已暂停")),
            ("running", Some(running), None, (Status::Running, "运行中 · 02:00")),
            ("accepted", Some(RunPhase::Staged), None, (Status::Pending, "等待运行")),
            ("unknown", Some(RunPhase::PendingStage), None, (Status::Pending, "待确认")),
            ("in-line", Some(RunPhase::Queued), None, (Status::Pending, "等待运行")),
            ("failed", Some(failed()), None, (Status::Error, "上次失败 · 12-06")),
            ("skipped", None, Some("skipped_overlap"), (Status::Warning, "今天 14:46")),
            ("not-begun", None, Some("error"), (Status::Error, "上次失败 · 12-06")),
            ("new", None, None, (Status::Pending, "今天 14:46")),
        ];
        let mut document = AutomationsDocument::default();
        for (name, phase, pass, _) in &cases {
            let id = AutomationId::new(*name).unwrap();
            let task = AutomationTask { id: id.clone(), name: (*name).to_owned(), ..world.hourly() };
            let next_due = Some(UtcTimestamp::from_epoch_millis(now.epoch_millis() + i64::from(HOUR)));
            let cloud = pass.map(|_| CloudPlace {
                schedule: codepuppy_contracts::entities::CloudScheduleId::new(format!("sch_{name}")).unwrap(),
                owner: CloudOwner { account: AccountId::new("acct_a").unwrap(), name: String::from("a") },
                enabled: true,
                next_due,
                stopped_by: None,
                was_due: false,
                wish: None,
            });
            document.tasks.push(TaskEntry {
                task: AutomationTask {
                    enabled: *name != "paused",
                    next_due: next_due.filter(|_| pass.is_none()),
                    ..task
                },
                agent: None,
                workspace_directory: None,
                options: codepuppy_automation::TaskOptions::default(),
                cloud,
                cloud_passes: pass.iter().map(|why| CloudPass { at: ago(60), reason: (*why).to_owned() }).collect(),
            });
            let run_id = AutomationRunId::new(format!("run_{name}")).unwrap();
            document.runs.extend(phase.clone().map(|phase| RunRecord {
                run_id: run_id.clone(),
                automation: id,
                slot: ago(2),
                catch_up: false,
                waited_for_engine: false,
                was_accepted: !matches!(phase, RunPhase::Queued | RunPhase::PendingStage),
                project: None,
                staged: StagedPromptRef {
                    run_id,
                    session_id: SessionId::new(format!("ses_{name}")).unwrap(),
                    message_id: MessageId::new(format!("msg_{name}")).unwrap(),
                },
                phase,
                stop_wanted: false,
                started_at: ago(2),
                updated_at: ago(1),
                cloud_jobs: Vec::new(),
                taken_in: BTreeSet::new(),
                summary: None,
                is_answer_unread: false,
                was_sign_in_unreadable: false,
                account: None,
                from_other_clock: false,
                by_hand: false,
            }));
        }
        *world.disk.automations.lock().unwrap() = Some(serde_json::to_vec(&document).unwrap());
        // Nobody answers for the runs that have not ended.
        world.inbox().unreachable.store(1, Ordering::SeqCst);
        let host = world.start();
        let windows = [open(&host), open(&host)];
        rest(&host);
        let listed = |window: WindowId| {
            let core = host.core.borrow();
            let list = core.automation_side(core.windows.get(&window).unwrap(), &core.settings.shared_snapshot()).list;
            let feature_automation::SideList::Tasks(rows) = list else { panic!("{list:?}") };
            rows.into_iter().map(|row| (row.name, row.status, row.detail)).collect::<Vec<_>>()
        };
        let expected =
            cases.iter().map(|(name, _, _, (status, words))| ((*name).to_owned(), status.clone(), (*words).to_owned()));
        let expected: Vec<_> = expected.collect();
        for (window, _) in &windows {
            assert_eq!(listed(*window), expected);
        }
        assert_eq!(host.failed_automations(), 2, "neither one that is paused nor a time the cloud passed over");

        // All the runs of a task are read for the table that lists them, and for nothing else.
        let read = || super::automation_host::HISTORIES_READ.take();
        let [(first_window, mut first), (second, _)] = windows;
        read();
        listed(second);
        assert_eq!((host.failed_automations(), read()), (2, 0));
        let page = || {
            let core = host.core.borrow();
            core.automation_props(core.windows.get(&first_window).unwrap(), &core.settings.shared_snapshot())
        };
        page();
        assert_eq!(read(), 1, "the table is on the page");
        press(&mut first, "automation/tab#2");
        read();
        page();
        assert_eq!(read(), 0, "it is not");
        press(&mut first, PAUSE_KEY);
        rest(&host);
        let said: Vec<_> = listed(second).into_iter().map(|(_, _, words)| words).collect();
        assert_eq!(said[5..], ["已暂停", "今天 14:46", "上次失败 · 12-06", "已暂停"].map(str::to_owned));
        assert_eq!(host.failed_automations(), 1);
    }

    /// The engine has the prompt, and nobody answers for it as the user stops the run. What was wanted last counts
    /// as soon as somebody does, also after a restart: it is withdrawn and never begins.
    #[test]
    fn a_run_that_is_stopped_while_nobody_answers_for_it_never_begins() {
        for restarts in [false, true] {
            let world = World::new(&format!("stopped-unheard-{restarts}")).with_hourly();
            let mut host = world.start();
            let (window, mut rt) = open(&host);
            world.inbox().lose(Loss::StageReceipt);
            world.clock.advance_millis(HOUR);
            drive(&host, "the run on record", |host| !runs(host).is_empty());
            rest(&host);
            press(&mut rt, "automation/stop-run");
            rest(&host);
            assert!(!has_ended(&host), "nobody said that it ended");
            assert!(reads(&mut rt, "正在停止，等待原运行确认结束"), "{:?}", host.job_error(window));
            if restarts {
                host.shutdown(PATIENCE);
                drop((rt, host));
                host = world.start_for_schedule();
            }
            world.inbox().unreachable.store(0, Ordering::SeqCst);
            world.pass(FOLLOW_EVERY);
            drive(&host, "the end", |host| has_ended(host) || runs_now(host));
            assert_eq!((only_run(&host).phase, world.inbox().counts()), (RunPhase::Cancelled, (1, 0, 0)));
        }
    }

    /// One after the other in the order they came, also those started by hand: each finds what the one before it
    /// left. One that waits already is not put in line again, and an end of the application changes nothing of it.
    #[test]
    fn automations_run_one_after_the_other() {
        let world = World::new("in-line").with_hourly();
        let named = |name: &str| AutomationTask {
            id: AutomationId::new(name).unwrap(),
            name: name.to_owned(),
            prompt: format!("write the {name}"),
            ..world.hourly()
        };
        let host = world.start();
        let (window, mut rt) = open(&host);
        world.clock.advance_millis(60_000);
        host.upsert_automation(named("digest")).unwrap();
        host.upsert_automation(AutomationTask { enabled: false, ..named("letter") }).unwrap();
        world.clock.advance_millis(HOUR - 60_000);
        drive(&host, "the first", runs_now);
        world.clock.advance_millis(60_000);
        drive(&host, "the second in line", |host| runs(host).len() == 2);
        for name in ["letter", "digest"] {
            host.automation_action(window, AutomationAction::RunNow(named(name).id)).unwrap();
            rest(&host);
        }
        assert_eq!((runs(&host).len(), world.inbox().counts()), (3, (1, 1, 1)), "{:?}", runs(&host));
        assert_eq!(host.job_error(window), None);
        host.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(named("digest").id));
        redraw(&mut rt);
        assert_eq!(drawn(&mut rt, "automation/run-0-status"), Some(said(Message::AutomationRunPending)));
        assert_eq!(drawn(&mut rt, "automation/run-0-result").as_deref(), Some("等前面的任务结束"));
        host.shutdown(PATIENCE);
        drop((rt, host));

        let host = world.start_for_schedule();
        for done in 1..=3 {
            drive(&host, "the next run", |_| world.inbox().counts() == (done, done, done));
            rest(&host);
            assert_eq!(world.inbox().counts(), (done, done, done), "one at a time: {:?}", runs(&host));
            let run = runs(&host).into_iter().find(|run| matches!(run.phase, RunPhase::Running { .. })).unwrap();
            world.inbox().finish(&run, completed());
            world.pass(FOLLOW_EVERY);
        }
        let told = world.inbox().prompts.lock().unwrap().clone();
        assert_eq!(told, ["write the brief", "write the digest", "write the letter"]);
    }

    /// The user takes the folder back while the engine is asked about the run. That is on record at once, and the
    /// run begins in its place on the engine that follows.
    #[test]
    fn a_folder_that_is_taken_back_while_a_run_is_due_is_on_record_until_the_run_begins() {
        let world = World::new("taken-back-meanwhile").with_hourly();
        let host = world.start();
        let (_, mut rt) = open(&host);
        let (engine, generation) = chat_turn(&host, "ses_chat");
        *world.inbox().loss.lock().unwrap() = Some(Loss::FolderOnceTold);
        world.clock.advance_millis(HOUR);
        drive(&host, "the record", has_ended);
        let record = only_run(&host);
        assert_eq!(record.phase, RunPhase::Failed { reason: RunFailureReason::NotReady });
        assert_eq!((world.inbox().counts(), drawn(&mut rt, "automation/run-0-time").as_deref()), ((0, 0, 0), Some("")));

        world.pass(RETRY_AFTER);
        drive(&host, "the run that waits", |host| only_run(host).phase == RunPhase::WaitsForEngine);
        engine.turn_ended_in(&session("ses_chat"), generation);
        world.pass(FOLLOW_EVERY);
        drive(&host, "the run", runs_now);
        assert_eq!((only_run(&host).run_id, world.inbox().counts()), (record.run_id, (1, 1, 1)));
    }

    /// A wake stays no longer for a run that waits than for a slot that is due.
    #[test]
    fn a_wake_gives_up_on_a_run_that_waits_while_no_engine_starts() {
        let world = World::new("taken-back-woken").with_hourly();
        let host = world.start();
        let (_, rt) = open(&host);
        chat_turn(&host, "ses_chat");
        world.engines.folder_taken_back();
        world.clock.advance_millis(HOUR);
        drive(&host, "the run on record", |host| !runs(host).is_empty());
        host.shutdown(PATIENCE);
        drop((rt, host));

        world.engines.go_offline(true);
        let host = world.start();
        let ends = ends_every_turn(&world);
        assert_eq!(woken(&world, &host), Woken::Done);
        drop(ends);
        assert_eq!((only_run(&host).phase, world.inbox().counts()), (RunPhase::WaitsForEngine, (0, 0, 0)));
        host.shutdown(PATIENCE);
        drop(host);
        world.engines.go_offline(false);
        let host = world.start_for_schedule();
        drive(&host, "the run", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    /// It was sent before the change and has not begun: it keeps no engine it is not to run on.
    #[test]
    fn a_staged_run_begins_on_the_engine_that_has_what_the_user_changed_since() {
        for (name, change) in CHANGES {
            let world = World::new(&format!("{name}-staged")).with_hourly();
            let host = world.start_for_schedule();
            world.inbox().lose(Loss::StageReceipt);
            world.clock.advance_millis(HOUR);
            drive(&host, "the run", |host| !runs(host).is_empty());
            rest(&host);
            world.inbox().unreachable.store(0, Ordering::SeqCst);
            change(&world.engines);
            world.pass(FOLLOW_EVERY);
            rest(&host);
            assert_eq!((only_run(&host).phase, world.inbox().counts()), (RunPhase::Staged, (1, 0, 0)), "{name}");
            world.pass(FOLLOW_EVERY);
            drive(&host, "the turn", runs_now);
            assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)), "{name}");
        }
    }

    /// Nothing works in it: the run begins at once, on the next engine.
    #[test]
    fn a_run_begins_at_once_when_the_engine_without_what_the_user_changed_has_no_work() {
        for (name, change) in CHANGES {
            let world = World::new(&format!("{name}-idle")).with_hourly();
            let host = world.start();
            let (window, _rt) = open(&host);
            let (engine, generation) = chat_turn(&host, "ses_chat");
            engine.turn_ended_in(&session("ses_chat"), generation);
            assert!(engine.is_running(EnginePurpose::Interactive), "{name}");
            change(&world.engines);
            host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
            drive(&host, "the run", runs_now);
            assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)), "{name}");
            assert!(!only_run(&host).waited_for_engine, "{name}");
        }
    }

    #[test]
    fn a_turn_lost_with_its_engine_starts_on_the_next_one_only_once_that_knows_nobody_attends_it() {
        let world = World::new("unattended-next").with_hourly();
        let host = world.start_for_schedule();
        world.inbox().lose(Loss::EngineAtSteer);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)));
        assert_eq!(unattended(&world), [only_run(&host).staged.session_id.as_str()]);

        // The next engine does not say so at first: the run waits, and nothing is lost.
        let world = World::new("unattended-next-silent").with_hourly();
        let host = world.start_for_schedule();
        world.inbox().lose(Loss::EngineAtSteer);
        let answers = [UnattendedDelivery::Acknowledged, UnattendedDelivery::Unanswered];
        world.inbox().extension.answers.lock().unwrap().extend(answers);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", |host| !runs(host).is_empty());
        rest(&host);
        assert_eq!((only_run(&host).phase, world.inbox().counts()), (RunPhase::Staged, (1, 0, 0)));
        world.pass(FOLLOW_EVERY);
        drive(&host, "the turn", runs_now);
        assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)));
    }

    /// The desktop hears that the engine ended before it counts what that confirmed, or only once the run is on record.
    /// Before, nothing was confirmed: the slot stays due and is tried again. After, the run goes to the next one at once.
    #[test]
    fn a_run_whose_engine_ends_once_it_confirmed_is_staged_on_the_next_one_only_once_that_confirmed() {
        for is_on_record in [false, true] {
            let world = World::new(&format!("unattended-stage-{is_on_record}")).with_hourly();
            let host = world.start_for_schedule();
            let held = if is_on_record { &world.disk.hold_pending_stage } else { &world.inbox().hold_told };
            let (is_there, goes_on) = hold_next(held);
            world.clock.advance_millis(HOUR);
            drive(&host, "the confirmation", |_| *is_there.0.lock().unwrap());
            world.engines.crash();
            let engine = host.core.borrow().server.engine().cloned().unwrap();
            let scheduled = EngineDemand::automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
            let key = engine.key(scheduled.purpose).unwrap();
            let is_ready = || {
                let slot = engine.registry().view(&key);
                slot.is_some_and(|slot| slot.state() == codepuppy_contracts::runtime::RuntimeState::Ready)
            };
            drive(&host, "the loss", |_| !is_ready());
            goes_on.send(()).unwrap();
            if !is_on_record {
                drive(&host, "the record", has_ended);
                rest(&host);
                let not_ready = RunPhase::Failed { reason: RunFailureReason::NotReady };
                let starts = world.engines.starts().len();
                assert_eq!((only_run(&host).phase, starts, world.inbox().counts()), (not_ready, 1, (0, 0, 0)));
                world.pass(RETRY_AFTER);
            }
            drive(&host, "the run", runs_now);
            let session = only_run(&host).staged.session_id;
            assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)), "{is_on_record}");
            assert_eq!(unattended(&world), [session.as_str()], "{is_on_record}");
        }
    }

    /// The task on disk asks to run as `agent`.
    fn asks_to_run_as(world: &World, agent: &str) {
        let mut file = world.disk.automations.lock().unwrap();
        let mut document: serde_json::Value = serde_json::from_slice(file.as_deref().unwrap()).unwrap();
        document["tasks"][0]["agent"] = agent.into();
        *file = Some(serde_json::to_vec(&document).unwrap());
    }

    #[test]
    fn a_task_that_asks_for_no_sandbox_is_refused_on_the_record_and_reaches_no_engine() {
        let world = World::new("unsandboxed").with_hourly();
        asks_to_run_as(&world, "codepuppy-unsandboxed");
        let host = world.start();
        let (window, mut rt) = open(&host);
        let warmed_up = world.engines.starts();
        world.clock.advance_millis(HOUR);
        drive(&host, "the refusal", has_ended);
        rest(&host);
        let phase = only_run(&host).phase;
        assert_eq!(phase, RunPhase::Failed { reason: RunFailureReason::UnsandboxedRefused });
        let recorded = serde_json::to_value(phase).unwrap();
        assert_eq!(recorded, serde_json::json!({ "kind": "failed", "reason": "unsandboxed-refused" }));
        assert_eq!((world.inbox().counts(), &world.engines.starts()), ((0, 0, 0), &warmed_up));
        assert_eq!(host.job_error(window), None);
        // The page has a note for this reason and for no other.
        assert!(drawn(&mut rt, "automation/run-0-result").is_some_and(|said| said.contains("无沙盒")));

        // By hand it is no different.
        world.pass(FOLLOW_EVERY);
        press(&mut rt, "automation/run-now");
        drive(&host, "the second refusal", |host| runs(host).len() == 2);
        rest(&host);
        assert_eq!((world.inbox().counts(), &world.engines.starts()), ((0, 0, 0), &warmed_up));
    }

    #[test]
    fn a_task_that_was_stored_with_another_tier_runs_on_the_automatic_one() {
        for agent in ["codepuppy-readonly", "codepuppy-ask"] {
            let world = World::new(agent).with_hourly();
            asks_to_run_as(&world, agent);
            let host = world.start_for_schedule();
            world.clock.advance_millis(HOUR);
            drive(&host, "the run", runs_now);
            assert_eq!(world.inbox().extension.known()[0].agent.as_deref(), Some("build"));
            assert_eq!(world.inbox().counts(), (1, 1, 1));
        }
    }

    // ── a run and the window it was started from ────────────────────────────────────────────

    #[test]
    fn closing_the_window_of_a_run_does_not_stop_it_while_the_engine_starts_or_the_turn_runs() {
        for while_starting in [true, false] {
            let world = World::new(if while_starting { "close-starting" } else { "close-running" }).with_hourly();
            let host = world.start();
            let (window, mut rt) = if while_starting { open_as_it_starts(&world, &host) } else { open(&host) };
            press(&mut rt, "automation/run-now");
            assert_eq!(host.job_error(window), None);
            if !while_starting {
                drive(&host, "the run", runs_now);
            }
            drop(rt);
            host.close_window(window);
            assert!(host.core.borrow().windows.ids().is_empty());
            world.engines.hold(false);
            drive(&host, "the run", runs_now);
            rest(&host);
            assert!(runs_now(&host));

            world.inbox().finish(&only_run(&host), completed());
            world.pass(FOLLOW_EVERY);
            drive(&host, "the end", has_ended);
            assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
            assert_eq!(world.inbox().counts(), (1, 1, 1));
            assert_eq!(world.engines.starts(), [EnginePurpose::Interactive]);
        }
    }

    #[test]
    fn an_engine_that_starts_slowly_holds_up_neither_the_page_nor_any_lane() {
        let world = World::new("slow-start").with_hourly();
        let host = world.start();
        let (window, mut rt) = open_as_it_starts(&world, &host);
        press(&mut rt, "automation/run-now");

        // The ledger takes a change, and the engine lane reads for the conversations.
        press(&mut rt, "automation/enabled");
        drive(&host, "the switch", |host| !host.automation_snapshot().unwrap().tasks[0].enabled);
        let read = Job::<AutomationScope>::on(LaneName::Engine, || Box::new(|_, _, _| Some(HostError::Interrupted)));
        host.core.borrow_mut().submit(read.asked_in(window)).unwrap();
        drive(&host, "the read", |host| host.job_error(window) == Some(HostError::Interrupted));
        assert_eq!((runs(&host).len(), world.engines.starts().len()), (0, 1), "the engine still starts");

        world.engines.hold(false);
        drive(&host, "the run", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    #[test]
    fn a_run_asked_for_under_an_earlier_account_does_not_start() {
        // The account changes while the engine starts, or once it is held and before the run is made.
        for ready in [false, true] {
            let world = World::new(&format!("account-{ready}")).with_hourly();
            let host = world.start();
            let (window, _rt) = if ready { open(&host) } else { open_as_it_starts(&world, &host) };
            let run_now = || host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
            let engine = host.core.borrow().server.engine().cloned().unwrap();
            if ready {
                run_now();
                drive(&host, "the first run", runs_now);
                world.inbox().finish(&only_run(&host), completed());
                world.pass(FOLLOW_EVERY);
                drive(&host, "its end", has_ended);
                rest(&host);
            }
            let before = (runs(&host), world.inbox().counts());
            run_now();
            let key = engine.key(EnginePurpose::Interactive).unwrap();
            let deadline = Instant::now() + PATIENCE;
            while ready && engine.registry().view(&key).unwrap().occupancy.leases == 0 {
                assert!(Instant::now() < deadline, "the engine was not asked for");
                std::thread::sleep(Duration::from_millis(1));
            }

            let epoch = AccountEpoch::new(2);
            host.core.borrow_mut().account.set_epoch(epoch);
            engine.account_changed(epoch);
            world.engines.hold(false);
            rest(&host);
            assert_eq!((runs(&host), world.inbox().counts()), before, "ready: {ready}");
            assert_eq!(host.job_error(window), None, "an account that has gone reports nothing");
            let core = host.core.borrow();
            let part = core.windows.get(&window).unwrap().parts.automation();
            assert!(!part.waits_for(&Press::Run(hourly())), "the button does not wait for ever");
        }
    }

    // ── lost receipts ───────────────────────────────────────────────────────────────────────

    #[test]
    fn a_lost_receipt_and_a_crash_are_settled_by_the_original_ids_without_a_second_trigger() {
        for loss in [Loss::Stage, Loss::StageReceipt, Loss::SteerReceipt] {
            let world = World::new(&format!("lost-{loss:?}")).with_hourly();
            let host = world.start_for_schedule();
            world.inbox().lose(loss);
            world.clock.advance_millis(HOUR);
            drive(&host, "the run", |host| !runs(host).is_empty());
            let run = only_run(&host);
            assert!(!run.phase.is_terminal(), "{loss:?}: what is not known is not an end: {:?}", run.phase);
            let sent = world.inbox().counts();
            drop(host);

            // The engine answers again, and the start only looks.
            world.inbox().unreachable.store(0, Ordering::SeqCst);
            let host = world.start_for_schedule();
            assert_eq!(world.inbox().counts(), sent, "{loss:?}: a start sends nothing");
            let found = only_run(&host);
            assert_eq!((&found.run_id, &found.staged), (&run.run_id, &run.staged), "{loss:?}");
            for _ in 0..20 {
                host.on_system_wake();
                turn(&host);
            }
            rest(&host);
            let run = only_run(&host);
            if loss == Loss::Stage {
                assert_eq!(run.phase, RunPhase::Failed { reason: RunFailureReason::NotAdmitted });
                assert_eq!(world.inbox().counts(), (1, 0, 0), "it is not sent again");
                continue;
            }
            assert!(runs_now(&host), "{loss:?}: {:?}", run.phase);
            assert_eq!(world.inbox().counts(), (1, 1, 1), "{loss:?}: one execution");
            world.inbox().finish(&run, completed());
            world.pass(FOLLOW_EVERY);
            drive(&host, "the end", has_ended);
            assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
        }
    }

    #[test]
    fn every_way_a_run_ends_has_words_of_its_own() {
        const STATUS: &str = "automation/run-0-status";
        let ends = [
            (completed(), Message::AutomationRunSucceeded),
            (TurnOutcome::Failed, Message::AutomationRunFailed),
            (TurnOutcome::BlockedByModeration, Message::AutomationRunBlocked),
            (TurnOutcome::Cancelled, Message::AutomationRunStopped),
        ];
        for (index, (outcome, label)) in ends.into_iter().enumerate() {
            let world = World::new(&format!("end-{index}")).with_hourly();
            let host = world.start();
            let (_, mut rt) = open(&host);
            press(&mut rt, "automation/run-now");
            drive(&host, "the run", runs_now);
            assert_eq!(drawn(&mut rt, STATUS), Some(said(Message::AutomationRunRunning)));
            if outcome == TurnOutcome::Cancelled {
                press(&mut rt, "automation/stop-run");
            } else {
                world.inbox().finish(&only_run(&host), outcome);
                world.pass(FOLLOW_EVERY);
            }
            drive(&host, "the end", has_ended);
            assert_eq!(drawn(&mut rt, STATUS), Some(said(label)));
            rest(&host);
            world.clock.advance_millis(HOUR / 2);
            drive(&host, "the idle stop", |_| world.engines.stops() == 1);
        }
    }

    // ── the first automation ────────────────────────────────────────────────────────────────

    #[test]
    fn a_first_automation_is_made_from_one_sentence_and_runs_when_it_is_due() {
        let world = World::new("made-by-hand");
        let host = world.start();
        let (window, mut rt) = open(&host);
        press(&mut rt, "automation/new-create");
        rest(&host);
        assert_eq!(tasks(&host), [], "without instructions there is no task");
        assert!(has(&mut rt, "automation/new-failure"));

        type_into(&mut rt, SENTENCE, "每天早上 9 点，");
        for event in [Ime::Preedit(String::from("hui zong"), None, Vec::new()), Ime::Commit(String::from("汇总"))] {
            rt.ime(event);
            redraw(&mut rt);
        }
        rt.key(KeyEvent { key: Key::Enter, mods: Mods::NONE });
        rt.key(KeyEvent { key: Key::Text(String::from("今天的进展")), mods: Mods::NONE });
        assert!(!has(&mut rt, "automation/new-failure"), "what was wrong before is not any more");
        let typed = || host.core.borrow().automation_text(window, SENTENCE).unwrap().1;
        assert_eq!(typed(), "每天早上 9 点，汇总\n今天的进展", "Return begins another line");
        rt.key(KeyEvent { key: Key::Enter, mods: Mods { alt: true, ..Mods::NONE } });
        redraw(&mut rt);
        assert!(typed().ends_with("进展\n"), "and so it does with ⌥");
        rt.key(KeyEvent { key: Key::Backspace, mods: Mods::NONE });
        assert_eq!(drawn(&mut rt, "automation/upcoming-0").as_deref(), Some("12 月 7 日 周日 09:00"));
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !tasks(host).is_empty());
        rest(&host);
        let made = tasks(&host);
        assert_eq!((made.len(), made[0].prompt.as_str()), (1, "汇总\n今天的进展"));
        assert_eq!((made[0].name.as_str(), made[0].enabled), ("汇总", true));
        assert_eq!(made[0].schedule, ScheduleSpec::cron("0 9 * * *").unwrap());
        assert_eq!((host.job_error(window), host.selected_automation(window)), (None, Some(made[0].id.clone())));
        assert_eq!(drawn(&mut rt, "automation/schedule").as_deref(), Some("每天 09:00"), "the page shows the new task");
        assert!(!has(&mut rt, "automation/new-create"), "one press, one task");

        world.clock.advance_millis(20 * HOUR);
        drive(&host, "its run", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
        assert_eq!(only_run(&host).automation, made[0].id);
    }

    /// Nobody chooses a time for the user: not where the sentence names one there is not, and not where a time
    /// chosen by hand would be forgotten with the next letter.
    #[test]
    fn a_time_there_is_not_waits_for_the_user_and_what_they_choose_stays_while_they_write_on() {
        let world = World::new("no-such-time");
        let host = world.start();
        let (window, mut rt) = open(&host);
        type_into(&mut rt, SENTENCE, "每天下午 25 点总结");
        assert!(!has(&mut rt, "automation/upcoming-0"));
        press(&mut rt, "automation/new-create");
        rest(&host);
        assert_eq!(tasks(&host), []);

        let new = || host.core.borrow().windows.get(&window).unwrap().parts.automation().new.clone().unwrap();
        let clocks = new().plan.clocks();
        let evening = clocks.iter().position(|clock| *clock == (18, 0)).unwrap();
        select(&mut rt, "automation/clock", evening);
        assert_eq!(new().plan.clock, Some((18, 0)));
        rt.key(KeyEvent { key: Key::Text(String::from("进展")), mods: Mods::NONE });
        type_into(&mut rt, SENTENCE, "进展");
        assert_eq!(new().plan.clock, Some((18, 0)));
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !tasks(host).is_empty());
        assert_eq!(tasks(&host)[0].schedule, ScheduleSpec::cron("0 18 * * *").unwrap());
    }

    /// Every template says when it runs, in either language, and is made under its own name.
    #[test]
    fn a_template_is_understood_in_either_language_and_keeps_its_name() {
        let schedules = ["0 9 * * 1-5", "0 2 * * *", "0 18 * * 5", "0 9 * * 1", "0 21 * * *"];
        for locale in [Locale::ZhCn, Locale::EnUs] {
            let read = automation_binding::templates(locale).map(|template| {
                codepuppy_automation::read_schedule(&template.sentence).schedule.unwrap_or_else(|| {
                    panic!("{} says no time", template.sentence);
                })
            });
            assert_eq!(read.collect::<Vec<_>>(), schedules.map(|cron| ScheduleSpec::cron(cron).unwrap()));
        }
        let world = World::new("template");
        let host = world.start();
        let (_, mut rt) = open(&host);
        press(&mut rt, "automation/template#2");
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !tasks(host).is_empty());
        let task = &tasks(&host)[0];
        assert_eq!((task.name.as_str(), &task.schedule), ("竞品周报", &ScheduleSpec::cron("0 18 * * 5").unwrap()));
        assert!(task.prompt.starts_with("整理竞品"), "{}", task.prompt);
    }

    /// The folder `name`, opened in `window` by typing its path.
    fn open_folder(host: &DesktopHost, window: WindowId, name: &str) -> CanonicalDirectory {
        let folder = std::env::temp_dir().join(name);
        codepuppy_storage::write_durable(
            &folder.join("README.md"),
            b"a project",
            codepuppy_contracts::storage::Confidentiality::Ordinary,
            &crate::PlatformWriteHardening,
        )
        .unwrap();
        host.workspace_action(window, WorkspaceAction::OpenDirectory { path: folder.to_str().unwrap().to_owned() })
            .unwrap();
        drive(host, "the folder", |host| host.chat(window).is_some_and(|chat| chat.directory.as_str().ends_with(name)));
        host.chat(window).unwrap().directory
    }

    /// AC-11: an automation belongs to the project it was made in. It runs there after the window went on to
    /// another one and the application was started again, in an engine that may write there; what the run asks
    /// while nobody listens is taken back although no window has that project open.
    #[test]
    fn an_automation_runs_in_the_project_it_was_made_in_wherever_the_window_went_since() {
        let world = World::new("made-in-a-project");
        let host = world.start();
        let (window, mut rt) = open(&host);
        let project = open_folder(&host, window, "cp-automation-project-made-in");
        host.set_surface(window, Surface::Automations);
        type_into(&mut rt, SENTENCE, "每小时 summarise");
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !host.automation_snapshot().unwrap().tasks.is_empty());
        let other = open_folder(&host, window, "cp-automation-project-went-to");
        assert_ne!(project, other);
        rest(&host);
        let kept: serde_json::Value =
            serde_json::from_slice(world.disk.automations.lock().unwrap().as_deref().unwrap()).unwrap();
        assert_eq!(kept["tasks"][0]["workspaceDirectory"], project.as_str(), "{kept}");
        drop((rt, host));

        let host = world.start();
        let (window, _rt) = open(&host);
        rest(&host);
        assert_ne!(host.chat(window).map(|chat| chat.directory), Some(project.clone()));
        // Those the windows went to are open as well.
        world.inbox().opened.lock().unwrap().clear();
        world.clock.advance_millis(HOUR);
        drive(&host, "its run", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
        let opened = world.inbox().opened.lock().unwrap().clone();
        assert_eq!(*world.inbox().projects.lock().unwrap(), [Some(project.clone())]);
        assert_eq!(opened.first(), Some(&(project.as_str().to_owned(), 0)), "before anything of the run was sent");
        assert!(opened.iter().all(|(folder, _)| folder == project.as_str()), "{opened:?}");

        let run = only_run(&host).staged.session_id;
        let form = format!(r#"{{ "id": "frm_1", "sessionID": "{}", "title": "?", "fields": [] }}"#, run.as_str());
        let asked = EngineElicitation {
            prompt: serde_json::from_str(&form).unwrap(),
            is_of_connector: false,
            directory: Ok(project.clone()),
        };
        world.inbox().questions.lock().unwrap().push((project, asked));
        world.inbox().says.lock().unwrap().push_back(EngineLiveNotification::Connected);
        rest(&host);
        assert_eq!(*world.inbox().taken_back.lock().unwrap(), ["frm_1"]);
    }

    /// Whoever opens the chat of a run goes to its project by their own hand, so whatever works for them writes there
    /// from then on (`child-process-write-fence` BR-03), also where they had closed the project everywhere.
    #[test]
    fn the_chat_of_a_run_opens_in_its_project_which_is_the_users_from_then_on() {
        let world = World::new("chat-of-a-run");
        let host = world.start();
        let (window, mut rt) = open(&host);
        let project = open_folder(&host, window, "cp-automation-project-of-a-chat");
        host.set_surface(window, Surface::Automations);
        type_into(&mut rt, SENTENCE, "每小时 summarise");
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !tasks(host).is_empty());
        host.workspace_action(window, WorkspaceAction::CloseWorkspace).unwrap();
        rest(&host);
        drop((rt, host));

        let host = world.start();
        let (window, mut rt) = open(&host);
        world.clock.advance_millis(HOUR);
        drive(&host, "its run", runs_now);
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        rest(&host);
        assert_ne!(host.chat(window).map(|chat| chat.directory), Some(project.clone()));
        // The run had it opened for itself.
        world.inbox().opened.lock().unwrap().clear();
        choose(&mut rt, "automation/run-0-menu", 0);
        drive(&host, "the chat", |host| host.chat(window).is_some_and(|chat| chat.directory == project));
        rest(&host);
        assert_eq!(host.chat(window).unwrap().session, Some(only_run(&host).staged.session_id));
        let opened = world.inbox().opened.lock().unwrap().clone();
        assert!(opened.iter().any(|(folder, _)| folder == project.as_str()), "{opened:?}");
    }

    /// A run is not sent while it is open whether it may write in its project. One the engine will not open
    /// keeps nothing back: what the run may not do there it is told as any other turn is.
    #[test]
    fn a_run_waits_until_it_is_known_whether_its_project_is_open_to_the_engine() {
        let world = World::new("project-unsure");
        let host = world.start();
        let (window, mut rt) = open(&host);
        let project = open_folder(&host, window, "cp-automation-project-unsure");
        host.set_surface(window, Surface::Automations);
        type_into(&mut rt, SENTENCE, "每小时 summarise");
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !host.automation_snapshot().unwrap().tasks.is_empty());
        rest(&host);
        let answers = [DirectoryOpened::Unconfirmed, DirectoryOpened::Refused];
        world.inbox().fence.lock().unwrap().extend(answers);
        world.clock.advance_millis(HOUR);
        drive(&host, "the refusal", |host| host.job_error(window).is_some());
        rest(&host);
        let not_ready = RunPhase::Failed { reason: RunFailureReason::NotReady };
        assert_eq!((only_run(&host).phase, world.inbox().counts()), (not_ready, (0, 0, 0)));

        world.pass(RETRY_AFTER);
        drive(&host, "the run", runs_now);
        assert_eq!((runs(&host).len(), world.inbox().counts()), (1, (1, 1, 1)), "the slot was still due");
        assert_eq!(*world.inbox().projects.lock().unwrap(), [Some(project)]);
    }

    // ── changing and removing an automation ─────────────────────────────────────────────────

    #[test]
    fn an_automation_is_changed_on_its_page_as_it_is_written_and_chosen() {
        const NAME: &str = feature_automation::TextInput::Name.key();
        const PROMPT: &str = feature_automation::TextInput::Prompt.key();
        let world = World::new("changed").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        let task = || tasks(&host)[0].clone();

        // A text is saved as soon as the user leaves it. Nobody has to say so.
        press(&mut rt, "automation/tab#1");
        type_into(&mut rt, PROMPT, " in full");
        assert_eq!(task().prompt, "write the brief", "it is still being written");
        type_into(&mut rt, NAME, "ing");
        drive(&host, "the instructions", |_| task().prompt == "write the brief in full");
        rt.key(KeyEvent { key: Key::Enter, mods: Mods::NONE });
        redraw(&mut rt);
        drive(&host, "the name", |_| task().name == "briefing");
        redraw(&mut rt);
        assert_eq!(drawn(&mut rt, "automation/content-saved"), Some(said(Message::CommonSaved)));
        world.pass(Duration::from_secs(2));
        rest(&host);
        assert!(!has(&mut rt, "automation/content-saved"), "it was said long enough");

        // Two choices in one breath: the second does not undo the first.
        press(&mut rt, "automation/tab#2");
        select(&mut rt, "automation/repeat", 0);
        press(&mut rt, "automation/notify");
        drive(&host, "the schedule", |_| task().schedule == ScheduleSpec::cron("0 9 * * *").unwrap());
        rest(&host);
        let notify = || host.core.borrow().automation.view().service().unwrap().options(&hourly()).notify;
        assert!(!notify());
        assert_eq!((host.job_error(window), task().id), (None, hourly()));

        // It runs as it is now, and only when it is due now.
        world.clock.advance_millis(HOUR);
        rest(&host);
        assert_eq!(runs(&host), []);
        world.clock.advance_millis(18 * HOUR + 14 * 60_000);
        drive(&host, "its run at nine", runs_now);
        assert_eq!(*world.inbox().prompts.lock().unwrap(), ["write the brief in full"]);
    }

    /// The keyboard leaves a text while letters are composed in it, and no click ended them. They stay there as they
    /// show, as in every other text, and are saved with it.
    #[test]
    fn unfinished_letters_stay_with_the_automation_they_were_written_for_and_are_saved_with_it() {
        const NAME: &str = feature_automation::TextInput::Name.key();
        const PROMPT: &str = feature_automation::TextInput::Prompt.key();
        let world = World::new("letters-left").with_hourly();
        let other = AutomationTask {
            id: AutomationId::new("other").unwrap(),
            name: String::from("tidy"),
            prompt: String::from("tidy up"),
            ..world.hourly()
        };
        world.start().upsert_automation(other.clone()).unwrap();
        let host = world.start();
        let (window, mut rt) = open(&host);
        let compose = |rt: &mut Runtime<crate::WindowShell>, field: &str, letters: &str| {
            press(rt, field);
            rt.ime(Ime::Preedit(letters.to_owned(), None, Vec::new()));
            redraw(rt);
        };

        press(&mut rt, &task_key(&hourly()));
        press(&mut rt, "automation/tab#1");
        compose(&mut rt, PROMPT, " zi liao");
        rt.update(|_, tx| tx.focus(NAME, true));
        assert!(system_ended(&mut rt), "the system goes on with it in the name");
        rest(&host);
        // A notice shows another one, whose texts have the same keys.
        compose(&mut rt, NAME, "ing");
        host.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(other.id.clone()));
        assert!(system_ended(&mut rt), "the system goes on with it in the other one");
        rest(&host);
        let texts = |id: &AutomationId| {
            let task = tasks(&host).into_iter().find(|task| task.id == *id).unwrap();
            (task.name, task.prompt)
        };
        let first = (String::from("briefing"), String::from("write the brief zi liao"));
        assert_eq!([texts(&hourly()), texts(&other.id)], [first, (other.name, other.prompt)]);

        // A new one is not there yet: it is only written on.
        let sentence = || host.core.borrow().automation_text(window, SENTENCE).map(|(_, text)| text);
        press(&mut rt, NEW_KEY);
        compose(&mut rt, SENTENCE, "mei tian");
        host.set_surface(window, Surface::Settings);
        assert!(system_ended(&mut rt));
        host.set_surface(window, Surface::Automations);
        redraw(&mut rt);
        assert_eq!(sentence().as_deref(), Some("mei tian"));
        compose(&mut rt, SENTENCE, " jiu dian");
        host.automation_action(window, AutomationAction::CancelNew).unwrap();
        system_ended(&mut rt);
        assert_eq!(sentence(), None, "what was given up does not come back with its last letters");
    }

    /// What was not written is not there: it runs neither now nor later, and the page keeps what was typed.
    #[test]
    fn a_new_automation_that_cannot_be_written_is_not_there_and_its_page_says_why() {
        let world = World::new("made-in-vain");
        let host = world.start();
        let (window, mut rt) = open(&host);
        type_into(&mut rt, SENTENCE, "每小时看一次邮件");
        world.disk.is_full.store(true, Ordering::SeqCst);
        press(&mut rt, "automation/new-create");
        rest(&host);
        assert_eq!(tasks(&host), []);
        assert!(has(&mut rt, "automation/new-failure"));
        assert_eq!(host.core.borrow().automation_text(window, SENTENCE).unwrap().1, "每小时看一次邮件");
        world.clock.advance_millis(2 * HOUR);
        rest(&host);
        assert_eq!((runs(&host), world.inbox().counts()), (Vec::new(), (0, 0, 0)));

        world.disk.is_full.store(false, Ordering::SeqCst);
        press(&mut rt, "automation/new-create");
        rest(&host);
        assert_eq!(tasks(&host).len(), 1);
        // A switch the disk did not take is where it was, on the page and for the schedule.
        world.disk.is_full.store(true, Ordering::SeqCst);
        press(&mut rt, "automation/enabled");
        rest(&host);
        assert!(tasks(&host)[0].enabled && host.job_error(window).is_some());
    }

    #[test]
    fn a_change_that_cannot_be_saved_stays_on_the_page_and_is_saved_again_from_there() {
        const NAME: &str = feature_automation::TextInput::Name.key();
        let world = World::new("change-lost").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        let row = |row: Row| {
            let core = host.core.borrow();
            let page = core.windows.get(&window).unwrap().parts.automation().page(&hourly()).cloned();
            page.unwrap().rows(core.kernel.clock.monotonic()).find(|(at, _)| *at == row).map(|(_, edit)| edit.clone())
        };

        // A name that is blank is not one, and what it was called stays until there is another.
        press(&mut rt, "automation/tab#1");
        press(&mut rt, NAME);
        (0..5).for_each(|_| {
            rt.key(KeyEvent { key: Key::Backspace, mods: Mods::NONE });
        });
        press(&mut rt, "automation/tab#1");
        rest(&host);
        let blank = page::Saving::Failed(HostError::OperationRefused(Message::AutomationNameBlank));
        assert_eq!(row(Row::Name).map(|edit| edit.saving), Some(blank));
        assert_eq!(tasks(&host)[0].name, "brief");
        type_into(&mut rt, NAME, "n");
        assert_eq!(row(Row::Name), None, "that is not what is wrong with this one");

        world.disk.is_full.store(true, Ordering::SeqCst);
        press(&mut rt, "automation/tab#2");
        press(&mut rt, "automation/notify");
        rest(&host);
        let failed = row(Row::Notify).unwrap();
        assert!(matches!(failed.saving, page::Saving::Failed(_)), "{failed:?}");
        assert_eq!(host.job_error(window), None, "the row says it, and nothing else has to");
        world.pass(Duration::from_secs(60));
        rest(&host);
        assert_eq!(row(Row::Notify), Some(failed), "it does not go away by itself");

        world.disk.is_full.store(false, Ordering::SeqCst);
        let again = UiIntent::Choose { listbox: "automation/save-again", index: Row::Notify as usize };
        host.automation_intent(window, again).unwrap();
        drive(&host, "the change", |_| {
            row(Row::Notify).is_some_and(|edit| matches!(edit.saving, page::Saving::Done(_)))
        });
        let stored = world.disk.automations.lock().unwrap().clone().unwrap();
        drop((rt, host));
        let host = world.start();
        host.schedule_l2_restore();
        host.flush_background();
        assert!(!host.core.borrow().automation.view().service().unwrap().options(&hourly()).notify);
        assert_eq!(world.disk.automations.lock().unwrap().clone(), Some(stored));
    }

    #[test]
    fn a_removed_automation_leaves_the_page_and_the_disk_and_its_run_is_stopped() {
        let world = World::new("removed").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        press(&mut rt, "automation/run-now");
        drive(&host, "the run", runs_now);
        let run = only_run(&host);
        choose(&mut rt, "automation/more", 0);
        drive(&host, "the removal", |host| tasks(host).is_empty());
        assert!(!has(&mut rt, "automation/schedule") && has(&mut rt, "automation/new-create"));
        assert_eq!((host.selected_automation(window), host.job_error(window)), (None, None));

        drive(&host, "the end of its run", |host| runs(host).is_empty());
        rest(&host);
        let ended = world.inbox().items.lock().unwrap().get(&run.staged.message_id).cloned();
        assert!(matches!(ended, Some(Item::Finished(TurnOutcome::Cancelled))), "{ended:?}");
        assert_eq!(unattended(&world), [""; 0]);
        let stored: serde_json::Value =
            serde_json::from_slice(world.disk.automations.lock().unwrap().as_deref().unwrap()).unwrap();
        assert_eq!((&stored["tasks"], &stored["runs"]), (&serde_json::json!([]), &serde_json::json!([])));

        // Nothing of it is ever due again, and its engine is not kept.
        world.clock.advance_millis(HOUR);
        drive(&host, "the idle stop", |_| world.engines.stops() == 1);
        rest(&host);
        assert_eq!((world.inbox().counts(), world.engines.starts().len()), ((1, 1, 1), 1));
    }

    // ── cloud jobs and reports ──────────────────────────────────────────────────────────────

    fn job(name: &str) -> CloudJobId {
        CloudJobId::new(name).unwrap()
    }

    /// Somebody signs in, whose the jobs are.
    fn somebody_is_in(host: &DesktopHost) {
        let account = host.account_service().unwrap();
        let now = host.core.borrow().kernel.clock.now_utc();
        account.complete_sign_in(account.snapshot().epoch, super::cloud::tests::grant(now)).unwrap();
        host.account_changed();
        rest(host);
    }

    #[test]
    fn a_cloud_job_of_the_run_shows_its_progress_and_its_end_and_the_report_reopens_without_a_rerun() {
        const STATUS: &str = "automation/run-0-cloud-0-status";
        for (end, label) in [
            (CloudJobState::Completed, Message::AutomationRunSucceeded),
            (CloudJobState::Failed, Message::AutomationRunFailed),
        ] {
            let world = World::new(&format!("cloud-{end:?}")).with_hourly();
            let host = world.start();
            let (window, mut rt) = open(&host);
            somebody_is_in(&host);
            press(&mut rt, "automation/run-now");
            drive(&host, "the run", runs_now);
            let run = only_run(&host);
            let tell = |state, steps| {
                let report = LinkedCloudJob { job: job("job_8"), state, steps };
                host.automation_cloud_job(&run.staged.session_id, report).unwrap();
            };
            world.cloud.accepts(job("job_8"));
            let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
            host.cloud_dispatch(&call).unwrap();
            tell(CloudJobState::Queued, None);
            world.inbox().finish(&run, completed());
            world.pass(FOLLOW_EVERY);
            rest(&host);
            assert!(runs_now(&host), "the turn is over, the job is not");
            assert_eq!(drawn(&mut rt, STATUS), Some(said(Message::AutomationRunPending)));

            world.cloud.moves(job("job_8"), "running");
            tell(CloudJobState::Running, Some(CloudJobSteps { completed: 3, total: 5 }));
            rest(&host);
            assert_eq!(drawn(&mut rt, STATUS), Some(said(Message::AutomationRunRunning)));
            assert_eq!(drawn(&mut rt, "automation/run-0-cloud-0").as_deref(), Some("job_8 · 3/5"));

            world.cloud.moves(job("job_8"), if end == CloudJobState::Failed { "failed" } else { "completed" });
            tell(end, Some(CloudJobSteps { completed: 5, total: 5 }));
            world.pass(CLOUD_EVERY);
            rest(&host);
            world.pass(FOLLOW_EVERY);
            drive(&host, "the end", has_ended);
            assert_eq!(drawn(&mut rt, STATUS), Some(said(label)));
            assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });

            rest(&host);
            let before = (world.inbox().counts(), world.inbox().probes.load(Ordering::SeqCst), only_run(&host));
            for _ in 0..2 {
                host.set_surface(window, Surface::Automations);
                shows_report(&mut rt);
                assert_eq!(host.preview_pane(window).unwrap().current().unwrap().resource, report());
                assert!(host.shows(window, Surface::Workspace), "the report is shown");
            }
            rest(&host);
            let after = (world.inbox().counts(), world.inbox().probes.load(Ordering::SeqCst), only_run(&host));
            assert_eq!(after, before, "a report is read, never made again");
        }
    }

    #[test]
    fn a_run_waits_for_its_cloud_job_until_the_cloud_says_it_ended_with_no_window_open() {
        let world = World::new("cloud-followed").with_hourly();
        let host = world.start_for_schedule();
        somebody_is_in(&host);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        rest(&host);
        let run = only_run(&host);
        world.cloud.accepts(job("job_9"));
        let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
        host.cloud_dispatch(&call).unwrap();
        let queued = LinkedCloudJob { job: job("job_9"), state: CloudJobState::Queued, steps: None };
        host.automation_cloud_job(&run.staged.session_id, queued).unwrap();
        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        rest(&host);
        assert!(runs_now(&host), "the turn is over, the job is not");

        let asked = world.cloud.asked();
        rest(&host);
        assert_eq!(world.cloud.asked(), asked, "the cloud was asked a moment ago");
        world.cloud.moves(job("job_9"), "running");
        world.pass(CLOUD_EVERY);
        drive(&host, "the progress", |host| only_run(host).cloud_jobs[0].state == CloudJobState::Running);
        assert!(runs_now(&host));
        world.cloud.moves(job("job_9"), "completed");
        world.pass(CLOUD_EVERY);
        drive(&host, "the end of the job", |host| only_run(host).cloud_jobs[0].state == CloudJobState::Completed);
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
        assert_eq!(world.inbox().counts(), (1, 1, 1));

        rest(&host);
        let asked = world.cloud.asked();
        world.pass(CLOUD_EVERY);
        rest(&host);
        assert_eq!(world.cloud.asked(), asked, "nobody waits for a job any more");
    }

    /// The cloud says once that a job ended, and the lane has no place for that just then. The run hears of it at the next
    /// look, and is not over with a job that runs for good.
    #[test]
    fn the_end_of_a_cloud_job_reaches_its_run_once_the_lane_has_a_place() {
        let world = World::new("cloud-heard-late").with_hourly();
        let host = world.start_for_schedule();
        somebody_is_in(&host);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        rest(&host);
        world.cloud.accepts(job("job_9"));
        let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
        host.cloud_dispatch(&call).unwrap();
        let queued = LinkedCloudJob { job: job("job_9"), state: CloudJobState::Queued, steps: None };
        host.automation_cloud_job(&only_run(&host).staged.session_id, queued).unwrap();
        rest(&host);
        let stands = || only_run(&host).cloud_jobs[0].state;

        world.cloud.moves(job("job_9"), "completed");
        world.pass(CLOUD_EVERY);
        let held = host.core.borrow_mut().fill_lane(LaneName::Automation);
        host.poll_automation_schedule();
        host.core.borrow_mut().empty_lane(LaneName::Cloud);
        let is_left = !host.core.borrow().automation.unrecorded.heard.is_empty();
        assert!(is_left, "the cloud said it, and the lane had no place");
        drop(held);
        host.core.borrow_mut().empty_lane(LaneName::Automation);
        assert_eq!(stands(), CloudJobState::Queued);
        rest(&host);
        assert_eq!(stands(), CloudJobState::Completed);
    }

    /// What the windows show is outdated, and the lane of the ledger takes nothing any more. Whoever waits for what is owed
    /// reads the ledger where they are.
    #[test]
    fn what_the_ledger_has_is_shown_though_its_lane_takes_nothing_any_more() {
        let world = World::new("read-here").with_hourly();
        let host = world.start_for_schedule();
        rest(&host);
        let name = || host.automation_snapshot().unwrap().tasks[0].name.clone();
        {
            let core = &mut *host.core.borrow_mut();
            let edit = TaskEdit { name: Some(String::from("evening brief")), ..TaskEdit::default() };
            let scope = &core.automation;
            scope.lock().update(&hourly(), edit, scope.ids.as_ref(), scope.clock.as_ref()).unwrap();
            core.kernel.lane(LaneName::Automation).close();
            core.outdate_ledgers();
        }
        assert_eq!(name(), "brief", "nobody read it yet");
        host.flush_background();
        assert_eq!(name(), "evening brief");
    }

    /// All that still runs of it is in the cloud, and costs the user. What a chat has there goes on.
    #[test]
    fn a_run_that_is_stopped_takes_its_cloud_jobs_along() {
        let world = World::new("cloud-stopped").with_hourly();
        let host = world.start();
        let (_, mut rt) = open(&host);
        somebody_is_in(&host);
        press(&mut rt, "automation/run-now");
        drive(&host, "the run", runs_now);
        let run = only_run(&host);
        for name in ["job_9", "job_chat"] {
            world.cloud.accepts(job(name));
            let body = format!(r#"{{"kind":"code-review","of":"{name}"}}"#);
            host.cloud_dispatch(&CloudToolCall::new(FirstPartyCloudTool::Dispatch, body.into_bytes())).unwrap();
        }
        let queued = LinkedCloudJob { job: job("job_9"), state: CloudJobState::Queued, steps: None };
        host.automation_cloud_job(&run.staged.session_id, queued).unwrap();
        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        rest(&host);
        assert!(runs_now(&host), "the turn is over, the job is not");

        press(&mut rt, "automation/stop-run");
        rest(&host);
        assert_eq!(*world.cloud.stopped.lock().unwrap(), [job("job_9")]);
        world.pass(FOLLOW_EVERY);
        rest(&host);
        assert!(reads(&mut rt, "正在停止，等待原运行确认结束"), "the cloud has not stopped its job yet");
        world.cloud.moves(job("job_9"), "cancelled");
        world.pass(CLOUD_EVERY);
        drive(&host, "the end of the job", |host| only_run(host).cloud_jobs[0].state == CloudJobState::Cancelled);
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        assert_eq!(only_run(&host).phase, RunPhase::Cancelled);
        assert_eq!(world.cloud.stopped.lock().unwrap().len(), 1);
    }

    /// What a task of the cloud made for a run waits for as long as nobody can say whether that goes on: while the
    /// automations are changed, before they were read, and while they cannot be.
    #[test]
    fn nobody_says_whether_a_run_goes_on_while_the_automations_are_changed_or_cannot_be_read() {
        let world = World::new("run-goes-on").with_hourly();
        let host = world.start();
        let (_, mut rt) = open(&host);
        press(&mut rt, "automation/run-now");
        drive(&host, "the run", runs_now);
        let run = only_run(&host).run_id;
        let says = |host: &DesktopHost| lock_at_once(host.core.borrow().automation.shared())?.goes_on(&run);
        assert_eq!(says(&host), Some(true));
        let held = hold_automation_lane(&host);
        assert_eq!(says(&host), None);
        held.send(()).unwrap();
        rest(&host);
        assert_eq!(says(&host), Some(true));
        press(&mut rt, "automation/stop-run");
        drive(&host, "the end", has_ended);
        assert_eq!(says(&host), Some(false));
        host.shutdown(PATIENCE);
        drop((rt, host));

        *world.disk.automations.lock().unwrap() = Some(b"{ torn".to_vec());
        let host = world.start();
        assert_eq!(says(&host), None, "they were not read yet");
        let (_, _rt) = open(&host);
        rest(&host);
        assert_eq!(says(&host), None);
        assert_eq!(host.core.borrow().automation.view().known(), automation_host::Known::Unreadable);
    }

    #[test]
    fn a_cloud_job_whose_end_cannot_arrive_any_more_claims_no_state_and_a_strangers_job_is_no_ones() {
        let world = World::new("cloud-gone").with_hourly();
        let host = world.start();
        let (_, mut rt) = open(&host);
        press(&mut rt, "automation/run-now");
        drive(&host, "the run", runs_now);
        let run = only_run(&host);
        let running = |name: &str| LinkedCloudJob { job: job(name), state: CloudJobState::Running, steps: None };
        host.automation_cloud_job(&SessionId::new("ses_chat").unwrap(), running("job_1")).unwrap();
        // The cloud domain tracks no such job for the account that is signed in now.
        host.automation_cloud_job(&run.staged.session_id, running("job_2")).unwrap();
        rest(&host);
        assert_eq!(drawn(&mut rt, "automation/run-0-cloud-0").as_deref(), Some("job_2"));
        assert!(!has(&mut rt, "automation/run-0-cloud-1") && !has(&mut rt, "automation/run-0-cloud-0-status"));
        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        assert!(!has(&mut rt, "automation/run-0-cloud-0-status"));
    }

    #[test]
    fn a_wall_clock_setback_realigns_plans_and_runs_on_time() {
        const DAY_MS: i64 = 24 * 3_600_000;
        // 2026-12-25 09:00 UTC+8 = 2026-12-25 01:00 UTC.
        const DEC25_0900_CST_UTC: i64 = 1_798_160_400_000;
        const DEC25_1000_CST_UTC: i64 = DEC25_0900_CST_UTC + 3_600_000;
        const DEC26_0900_CST_UTC: i64 = DEC25_0900_CST_UTC + DAY_MS;
        const DEC27_1000_CST_UTC: i64 = DEC25_1000_CST_UTC + 2 * DAY_MS;
        const DEC28_0900_CST_UTC: i64 = DEC25_0900_CST_UTC + 3 * DAY_MS;

        let mut world = World::new("clock-setback");
        world.clock = Arc::new(Clock {
            awake: ManualClock::starting_at(UtcTimestamp::from_epoch_millis(DEC27_1000_CST_UTC)),
            slept_millis: AtomicI64::new(0),
            wall: AtomicI32::new(480),
        });
        let world = world.with(ScheduleSpec::cron("0 9 * * *").unwrap());
        let host = world.start();
        let (_, mut rt) = open(&host);
        assert_eq!(tasks(&host)[0].next_due, Some(UtcTimestamp::from_epoch_millis(DEC28_0900_CST_UTC)));
        // Establish WakeDetector baseline.
        rest(&host);

        // Set system wall clock back 2 days to 2026-12-25 10:00 UTC+8 while monotonic advances slightly.
        world.clock.adjust_wall_millis(-2 * DAY_MS);
        world.clock.advance_millis(1_000);
        rest(&host);
        assert_eq!(
            tasks(&host)[0].next_due,
            Some(UtcTimestamp::from_epoch_millis(DEC26_0900_CST_UTC)),
            "daily plan must realign to Dec 26 09:00 instead of standing still until Dec 28"
        );
        assert_eq!(drawn(&mut rt, "automation/next-run").as_deref(), Some("明天 09:00"));

        // Advance to Dec 26 09:00 UTC+8 and verify it runs on time.
        world.clock.advance_millis(23 * HOUR);
        drive(&host, "the run after clock setback", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    #[test]
    fn zone_is_never_hidden_as_utc_by_a_damaged_ledger_or_reload() {
        let world = World::new("damaged-zone");
        world.clock.wall.store(480, Ordering::SeqCst);
        *world.disk.automations.lock().unwrap() = Some(b"{ torn ledger".to_vec());
        let host = world.start();
        let (_, _rt) = open(&host);
        rest(&host);
        let now = world.clock.now_utc();
        assert_eq!(
            host.core.borrow().automation.view().zone().unwrap().offset_minutes(now),
            480,
            "a damaged ledger must not leave the host zone at UTC+0"
        );

        // Clear the damaged file, switch wall timezone to UTC-5, and reload (as ClearedRoot::read does).
        *world.disk.automations.lock().unwrap() = None;
        world.clock.wall.store(-300, Ordering::SeqCst);
        {
            let mut core = host.core.borrow_mut();
            let view = {
                let mut automation_host = core.automation.shared().lock().unwrap();
                automation_host.reload();
                automation_host.view()
            };
            core.automation.cleared(view);
        }
        assert_eq!(
            host.core.borrow().automation.view().zone().unwrap().offset_minutes(now),
            -300,
            "reload must refresh the real timezone instead of keeping UTC+0 or a stale offset"
        );
    }

    #[test]
    fn opened_reports_go_with_the_window_the_task_or_the_run() {
        use codepuppy_contracts::entities::PartId;
        use codepuppy_session::timeline::{
            HistoryExecution, HistoryMessage, HistoryPart, MessageFacts, MessageRole, TextPart,
        };

        let make_rich = |msg: &str, part: &str| PreviewResourceRef::RichBlock {
            message_id: MessageId::new(msg).unwrap(),
            part_id: PartId::new(part).unwrap(),
        };
        let put_history = |world: &World, session: &SessionId, msg: &str, part: &str, body: &str| {
            let history = HistorySnapshot {
                generation: EngineGeneration::new(1),
                seq: EventSeq::new(1),
                messages: vec![HistoryMessage {
                    id: MessageId::new(msg).unwrap(),
                    role: MessageRole::Assistant,
                    turn_id: None,
                    facts: MessageFacts::default(),
                    parts: vec![HistoryPart {
                        id: PartId::new(part).unwrap(),
                        payload: PartPayload::Text(TextPart { text: body.to_owned() }),
                    }],
                }],
                execution: HistoryExecution::Idle,
                inbox: Vec::new(),
                checkpoint: None,
                last_agent: None,
                last_model: None,
            };
            world.inbox().histories.lock().unwrap().insert(session.clone(), history);
        };

        // 1. Report goes with the window(s) that opened it.
        {
            let world = World::new("report-window").with_hourly();
            let host = world.start();
            let (w1, mut rt1) = open(&host);
            let (w2, mut rt2) = open(&host);
            press(&mut rt1, "automation/run-now");
            drive(&host, "run", runs_now);
            let run = only_run(&host);
            let rich = make_rich("msg_win", "msg_win:text:0");
            put_history(&world, &run.staged.session_id, "msg_win", "msg_win:text:0", "report text window");
            world.inbox().finish(&run, TurnOutcome::Completed { report: rich.clone() });
            world.pass(FOLLOW_EVERY);
            drive(&host, "end", has_ended);
            shows_report(&mut rt1);
            drive(&host, "w1 report cached", |host| host.core.borrow().automation.report(&rich).is_some());
            shows_report(&mut rt2);
            rest(&host);
            assert_eq!(host.core.borrow().automation.report(&rich), Some("report text window"));

            host.close_window(w1);
            rest(&host);
            assert_eq!(
                host.core.borrow().automation.report(&rich),
                Some("report text window"),
                "second window still holds the opened report"
            );
            host.close_window(w2);
            rest(&host);
            assert_eq!(
                host.core.borrow().automation.report(&rich),
                None,
                "report must be released once every window that opened it has closed"
            );
            host.shutdown(PATIENCE);
        }

        // 2. Report goes with the task when the task is deleted.
        {
            let world = World::new("report-task").with_hourly();
            let host = world.start();
            let (w1, mut rt1) = open(&host);
            press(&mut rt1, "automation/run-now");
            drive(&host, "run", runs_now);
            let run = only_run(&host);
            let rich = make_rich("msg_task", "msg_task:text:0");
            put_history(&world, &run.staged.session_id, "msg_task", "msg_task:text:0", "report text task");
            world.inbox().finish(&run, TurnOutcome::Completed { report: rich.clone() });
            world.pass(FOLLOW_EVERY);
            drive(&host, "end", has_ended);
            shows_report(&mut rt1);
            drive(&host, "report cached", |host| host.core.borrow().automation.report(&rich).is_some());

            host.set_surface(w1, Surface::Automations);
            choose(&mut rt1, "automation/more", 0);
            drive(&host, "task deleted", |host| tasks(host).is_empty());
            rest(&host);
            assert_eq!(
                host.core.borrow().automation.report(&rich),
                None,
                "report must be released when its task is deleted"
            );
            host.shutdown(PATIENCE);
        }

        // 3. Report goes with the run when the run is pruned out of history.
        {
            let world = World::new("report-run").with_hourly();
            let host = world.start();
            let (_, mut rt1) = open(&host);
            press(&mut rt1, "automation/run-now");
            drive(&host, "first run", runs_now);
            let first = only_run(&host);
            let rich = make_rich("msg_run0", "msg_run0:text:0");
            put_history(&world, &first.staged.session_id, "msg_run0", "msg_run0:text:0", "report text run 0");
            world.inbox().finish(&first, TurnOutcome::Completed { report: rich.clone() });
            world.pass(FOLLOW_EVERY);
            drive(&host, "first end", has_ended);
            shows_report(&mut rt1);
            drive(&host, "first report cached", |host| host.core.borrow().automation.report(&rich).is_some());

            // Run MAX_HISTORY_PER_AUTOMATION more runs inline so the first run is pruned out of the ledger.
            for idx in 1..=codepuppy_automation::runner::MAX_HISTORY_PER_AUTOMATION {
                world.clock.advance_millis(1_000);
                let begun = host
                    .core
                    .borrow_mut()
                    .automation_inline(|h, ids, clock| h.run_now(&hourly(), None, ids, clock))
                    .unwrap();
                let BeginOutcome::Started { run_id, .. } = begun else { panic!("expected start {idx}") };
                host.settle_automation(&run_id, completed()).unwrap();
            }
            rest(&host);
            assert_eq!(
                host.core.borrow().automation.report(&rich),
                None,
                "report must be released when its run is pruned from history"
            );
            host.shutdown(PATIENCE);
        }
    }

    #[test]
    fn a_plan_on_automatic_with_user_own_key_never_lands_on_platform_model() {
        use codepuppy_models::Payer;

        let own_model =
            EngineModelRef { provider_id: ProviderId::new("lab").unwrap(), model_id: ModelId::new("lab-1").unwrap() };
        let own_second =
            EngineModelRef { provider_id: ProviderId::new("lab").unwrap(), model_id: ModelId::new("lab-2").unwrap() };
        let platform_model = EngineModelRef {
            provider_id: ProviderId::new("codepuppy").unwrap(),
            model_id: ModelId::new("deepseek-v4-flash").unwrap(),
        };
        let world = World::new("auto-payer").without_default_model();
        *world.inbox().registered_models.lock().unwrap() =
            vec![platform_model.clone(), own_model.clone(), own_second.clone()];
        let host = world.start();
        let (window, mut rt) = open(&host);
        // Configure an account running on the user's own endpoint/key (signed out / no platform credit)
        // while settings.ui.models.new_chat stays "" (自动).
        host.account_service()
            .unwrap()
            .apply(codepuppy_account::Command::SetServiceKey {
                service: codepuppy_account::ServiceAt {
                    provider: own_model.provider_id.clone(),
                    address: String::from("https://lab.example.test/v1"),
                },
                api_key: codepuppy_contracts::primitives::Redacted::new(String::from("sk-lab-user")),
            })
            .unwrap();
        host.edit_custom_providers(CustomProviderEdit::Add(CustomProviderEntryV1 {
            provider_id: own_model.provider_id.clone(),
            display_name: String::from("Lab"),
            protocol: ProviderProtocol::OpenAiCompatible,
            base_url: String::from("https://lab.example.test/v1"),
            models: vec![
                CustomModelEntryV1 { id: own_model.model_id.clone(), image_input: false },
                CustomModelEntryV1 { id: own_second.model_id.clone(), image_input: false },
            ],
            enabled: true,
            has_credential: true,
        }))
        .unwrap();
        host.account_changed();
        rest(&host);
        assert!(host.settings_snapshot().ui.as_ref().is_none_or(|ui| ui.value.models.new_chat.is_empty()));

        // Cold-start natural-language parsing on 自动 starts the engine and still carries the user's own-key model.
        let (_, mut rt_ask) = unclear(&host);
        press(&mut rt_ask, ASK);
        rest(&host);
        let asked_models = world.inbox().asked_models.lock().unwrap().clone();
        assert_eq!(asked_models, [Some(own_model.clone())]);
        assert_eq!(asked_models[0].as_ref().map(|m| Payer::of(&m.provider_id)), Some(Payer::User));
        world
            .engines
            .inbox
            .say("{\"name\":\"检查\",\"schedule\":{\"kind\":\"cron\",\"expr\":\"0 9 * * *\"},\"prompt\":\"检查\"}");
        answers(&world, &host, done());

        // Create a plan on 自动: it stays None (自动) in the ledger and resolves anew to the user's own key at run time.
        type_into(&mut rt, SENTENCE, "每天早上 9 点，整理今日笔记");
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !tasks(host).is_empty());
        let task_id = tasks(&host)[0].id.clone();
        let stored_model = host.core.borrow().automation.view().service().unwrap().options(&task_id).model;
        assert_eq!(stored_model, None, "plan created on 自动 must stay None in the ledger: {stored_model:?}");

        // Run the plan and check what reached the engine.
        press(&mut rt, "automation/run-now");
        drive(&host, "the run", runs_now);
        let staged = world.inbox().models.lock().unwrap().clone();
        assert_eq!(staged, [Some(own_model.clone())]);
        let run = only_run(&host);
        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);

        // Even a pre-existing stored plan with options.model = None (自动) must not stage None or Platform.
        host.upsert_automation(world.hourly()).unwrap();
        assert_eq!(host.core.borrow().automation.view().service().unwrap().options(&hourly()).model, None);
        host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
        drive(&host, "second run", |host| runs(host).len() == 2 && runs_now(host));
        let staged = world.inbox().models.lock().unwrap().clone();
        assert_eq!(staged.last().cloned().flatten(), Some(own_model.clone()));
        assert_eq!(staged.last().unwrap().as_ref().map(|m| Payer::of(&m.provider_id)), Some(Payer::User));
        let second = runs(&host).last().unwrap().clone();
        world.inbox().finish(&second, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "second end", has_ended);

        // Signed-in account without platform credit still resolves to the user's own key on 自动.
        somebody_is_in(&host);
        host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
        drive(&host, "third run signed in", |host| runs(host).len() == 3 && runs_now(host));
        let staged = world.inbox().models.lock().unwrap().clone();
        assert_eq!(staged.last().cloned().flatten(), Some(own_model));
        assert_eq!(staged.last().unwrap().as_ref().map(|m| Payer::of(&m.provider_id)), Some(Payer::User));
        let third = runs(&host).last().unwrap().clone();
        world.inbox().finish(&third, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "third end", has_ended);

        // The user's own explicit saved default always counts.
        host.providers_action(
            window,
            feature_models::providers::ProvidersAction::SetNewChatModel(String::from("lab/lab-2")),
        )
        .unwrap();
        drive(&host, "saved default", |host| {
            host.settings_snapshot().ui.is_some_and(|ui| ui.value.models.new_chat == "lab/lab-2")
        });
        assert_eq!(host.core.borrow().automation_model(), Some(own_second));
        host.shutdown(PATIENCE);
    }

    #[test]
    fn automatic_plan_stays_none_in_ledger_and_follows_payer_changes_and_edits() {
        use codepuppy_account::AccountStatusV1;
        use codepuppy_models::Payer;

        let own_model =
            EngineModelRef { provider_id: ProviderId::new("lab").unwrap(), model_id: ModelId::new("lab-1").unwrap() };
        let platform_model = EngineModelRef {
            provider_id: ProviderId::new("codepuppy").unwrap(),
            model_id: ModelId::new("deepseek-v4-flash").unwrap(),
        };
        let world = World::new("auto-stays-none").without_default_model().with_platform_catalog();
        *world.inbox().registered_models.lock().unwrap() = vec![platform_model.clone(), own_model.clone()];
        let host = world.start();
        let (window, mut rt) = open(&host);

        // Sign in with verified platform credit and also configure an own key, keeping new_chat on 自动 ("").
        somebody_is_in(&host);
        let account = host.account_service().unwrap();
        let status_with_credit = AccountStatusV1::decode(
            br#"{"schema_version":1,"account":{"suspended":false,"plan":{"status":"active","tier":"member"},"wallet":{"balance_fen":100000,"available_fen":100000},"admission":{"ok":true}}}"#,
        )
        .unwrap();
        account
            .apply(codepuppy_account::Command::RecordAccountStatus {
                expected_epoch: account.snapshot().epoch,
                status: status_with_credit,
            })
            .unwrap();
        account
            .apply(codepuppy_account::Command::SetServiceKey {
                service: codepuppy_account::ServiceAt {
                    provider: own_model.provider_id.clone(),
                    address: String::from("https://lab.example.test/v1"),
                },
                api_key: codepuppy_contracts::primitives::Redacted::new(String::from("sk-lab-user")),
            })
            .unwrap();
        host.edit_custom_providers(CustomProviderEdit::Add(CustomProviderEntryV1 {
            provider_id: own_model.provider_id.clone(),
            display_name: String::from("Lab"),
            protocol: ProviderProtocol::OpenAiCompatible,
            base_url: String::from("https://lab.example.test/v1"),
            models: vec![CustomModelEntryV1 { id: own_model.model_id.clone(), image_input: false }],
            enabled: true,
            has_credential: true,
        }))
        .unwrap();
        host.account_changed();
        rest(&host);
        assert_eq!(host.core.borrow().automation_model(), Some(platform_model.clone()));

        // Create a plan on 自动 while credit holds: ledger MUST store model = None (自动), NOT platform_model.
        type_into(&mut rt, SENTENCE, "每天早上 9 点，整理今日笔记");
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !tasks(host).is_empty());
        let task_id = tasks(&host)[0].id.clone();
        assert_eq!(
            host.core.borrow().automation.view().service().unwrap().options(&task_id).model,
            None,
            "自动 chosen by user must stay None in the ledger"
        );

        // Editing the plan keeps model = None.
        let edit = TaskEdit { prompt: Some(String::from("整理今日笔记并列出待办")), ..TaskEdit::default() };
        host.core.borrow_mut().automation_inline(|h, ids, clock| h.update(&task_id, edit, ids, clock)).unwrap();
        assert_eq!(host.core.borrow().automation.view().service().unwrap().options(&task_id).model, None);

        // First run while credit holds -> resolves to platform_model for that run only.
        host.automation_action(window, AutomationAction::RunNow(task_id.clone())).unwrap();
        drive(&host, "first run with credit", runs_now);
        assert_eq!(world.inbox().models.lock().unwrap().last().cloned().flatten(), Some(platform_model));
        let first = only_run(&host);
        world.inbox().finish(&first, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "first end", has_ended);

        // Credit is gone (negative balance, no plan) and own key is there -> next run resolves anew to own_model!
        let status_no_credit = AccountStatusV1::decode(
            br#"{"schema_version":1,"account":{"suspended":false,"plan":{"status":"none","tier":"free"},"wallet":{"balance_fen":-1,"available_fen":-1},"admission":{"ok":false}}}"#,
        )
        .unwrap();
        account
            .apply(codepuppy_account::Command::RecordAccountStatus {
                expected_epoch: account.snapshot().epoch,
                status: status_no_credit,
            })
            .unwrap();
        host.account_changed();
        rest(&host);
        host.automation_action(window, AutomationAction::RunNow(task_id)).unwrap();
        drive(&host, "second run without credit", |host| runs(host).len() == 2 && runs_now(host));
        let second_model = world.inbox().models.lock().unwrap().last().cloned().flatten();
        assert_eq!(
            second_model.as_ref().map(|m| Payer::of(&m.provider_id)),
            Some(Payer::User),
            "after credit is gone, 自动 plan must re-resolve to user's own key: {second_model:?}"
        );
        assert_eq!(second_model, Some(own_model));
        host.shutdown(PATIENCE);
    }

    #[test]
    fn unattended_start_waits_for_account_balance_before_spending_own_key() {
        use codepuppy_models::Payer;

        let own_model =
            EngineModelRef { provider_id: ProviderId::new("lab").unwrap(), model_id: ModelId::new("lab-1").unwrap() };
        let platform_model = EngineModelRef {
            provider_id: ProviderId::new("codepuppy").unwrap(),
            model_id: ModelId::new("deepseek-v4-flash").unwrap(),
        };
        let world = World::new("await-balance").without_default_model().with_platform_catalog();
        let mut task = world.hourly();
        task.catch_up = CatchUpPolicy::RunOnceOnWake;
        world.start().upsert_automation(task).unwrap();
        *world.inbox().registered_models.lock().unwrap() = vec![platform_model.clone(), own_model.clone()];
        // Cloud cannot answer balance yet.
        world.cloud.set_account_status(None);
        let host = world.start_for_schedule();
        // Configure user's own key and sign in WITHOUT recording account status (verified == false).
        let account = host.account_service().unwrap();
        account
            .apply(codepuppy_account::Command::SetServiceKey {
                service: codepuppy_account::ServiceAt {
                    provider: own_model.provider_id.clone(),
                    address: String::from("https://lab.example.test/v1"),
                },
                api_key: codepuppy_contracts::primitives::Redacted::new(String::from("sk-lab-user")),
            })
            .unwrap();
        host.edit_custom_providers(CustomProviderEdit::Add(CustomProviderEntryV1 {
            provider_id: own_model.provider_id.clone(),
            display_name: String::from("Lab"),
            protocol: ProviderProtocol::OpenAiCompatible,
            base_url: String::from("https://lab.example.test/v1"),
            models: vec![CustomModelEntryV1 { id: own_model.model_id.clone(), image_input: false }],
            enabled: true,
            has_credential: true,
        }))
        .unwrap();
        somebody_is_in(&host);
        assert!(
            !crate::bindings::account::facts(&account.snapshot()).verified,
            "balance must be unverified before status arrives"
        );

        // Scheduled slot comes due while balance is unknown: must NOT start engine or spend own key!
        world.clock.advance_millis(HOUR);
        rest(&host);
        assert_eq!(
            (world.engines.starts().len(), world.inbox().counts()),
            (0, (0, 0, 0)),
            "unattended start must wait for balance instead of spending user's own key"
        );

        // After RETRY_AFTER with balance still unknown -> recorded as today's NotStarted, still zero engine starts.
        world.pass(RETRY_AFTER);
        rest(&host);
        assert_eq!(world.engines.starts().len(), 0);
        assert_eq!(only_run(&host).phase, RunPhase::Failed { reason: RunFailureReason::NotStarted });

        // Once balance becomes known with credit, the next retry starts and uses the platform model (not own key).
        world.cloud.set_account_status(Some(100_000));
        world.pass(RETRY_AFTER);
        drive(&host, "the run after balance arrives", runs_now);
        let staged = world.inbox().models.lock().unwrap().clone();
        assert_eq!(staged, [Some(platform_model)]);
        assert_eq!(staged[0].as_ref().map(|m| Payer::of(&m.provider_id)), Some(Payer::Platform));
        host.shutdown(PATIENCE);
    }

    #[test]
    fn attach_clock_does_not_read_zone_before_restore() {
        struct CountingClock {
            inner: ManualClock,
            offset_reads: AtomicUsize,
        }

        impl ClockPort for CountingClock {
            fn now_utc(&self) -> UtcTimestamp {
                self.inner.now_utc()
            }

            fn monotonic(&self) -> MonotonicInstant {
                self.inner.monotonic()
            }

            fn local_offset_seconds(&self, _: UtcTimestamp) -> i32 {
                self.offset_reads.fetch_add(1, Ordering::SeqCst);
                480 * 60
            }
        }

        let clock = Arc::new(CountingClock {
            inner: ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000)),
            offset_reads: AtomicUsize::new(0),
        });
        let ids = SequentialIdMint::default();
        let mut host = AutomationHost::unread(Box::new(Disk::default()), None, None);
        host.attach_clock(Arc::clone(&clock) as Arc<dyn ClockPort>);
        assert_eq!(
            clock.offset_reads.load(Ordering::SeqCst),
            0,
            "attach_clock must only store the clock and never read the zone on the drawing thread"
        );
        assert!(host.view().zone().is_none(), "unread host must report unknown zone honestly instead of UTC+0");

        host.restore(&ids, clock.as_ref());
        assert!(clock.offset_reads.load(Ordering::SeqCst) > 0, "restore reads the zone off the drawing thread");
        assert_eq!(host.view().zone().unwrap().offset_minutes(clock.now_utc()), 480);
    }

    /// Somebody else is signed in, and the windows have drawn that.
    fn switch_account_now(host: &DesktopHost, who: Option<&str>) {
        switch_account_unseen(host, who);
        let mut core = host.core.borrow_mut();
        for window in core.windows.ids() {
            let state = core.windows.get_mut(&window).unwrap();
            state.presented = None;
            state.frame_begins();
        }
    }

    fn switch_account_unseen(host: &DesktopHost, who: Option<&str>) {
        let account = host.account_service().unwrap();
        if account.snapshot().account.is_some() {
            account.apply(codepuppy_account::Command::SignOut).unwrap();
        }
        if let Some(who) = who {
            let now = host.core.borrow().kernel.clock.now_utc();
            let mut grant = super::cloud::tests::grant(now);
            grant.identity.account_id = AccountId::new(who).unwrap();
            grant.identity.display_name = who.to_owned();
            grant.identity.masked_phone_or_email = format!("{who}@example.test");
            account.complete_sign_in(account.snapshot().epoch, grant).unwrap();
        }
        host.account_changed();
    }

    #[test]
    fn c1_2_following_earlier_run_does_not_bypass_balance_wait_for_next_start() {
        let own_model =
            EngineModelRef { provider_id: ProviderId::new("lab").unwrap(), model_id: ModelId::new("lab-1").unwrap() };
        let platform_model = EngineModelRef {
            provider_id: ProviderId::new("codepuppy").unwrap(),
            model_id: ModelId::new("deepseek-v4-flash").unwrap(),
        };
        let world = World::new("c1-2-follow-balance").without_default_model().with_platform_catalog();
        let x_id = AutomationId::new("auto_x_byok").unwrap();
        {
            use codepuppy_automation::TaskOptions;
            let setup = world.start();
            let task_x = AutomationTask {
                id: x_id.clone(),
                name: String::from("自备任务"),
                schedule: ScheduleSpec::Interval { every_minutes: 600 },
                ..world.hourly()
            };
            let opts = TaskOptions { model: Some(own_model.clone()), ..TaskOptions::default() };
            setup
                .core
                .borrow_mut()
                .automation_inline(|h, ids, clock| {
                    h.in_ledger(ids, clock, |service, ctx| service.upsert_task_in(task_x, None, opts, ctx))
                })
                .unwrap();
            let mut task_y = world.hourly();
            task_y.catch_up = CatchUpPolicy::RunOnceOnWake;
            setup.upsert_automation(task_y).unwrap();
        }
        *world.inbox().registered_models.lock().unwrap() = vec![platform_model, own_model.clone()];
        world.cloud.set_account_status(None);
        let host = world.start();
        let (window, _rt) = open(&host);

        let account = host.account_service().unwrap();
        account
            .apply(codepuppy_account::Command::SetServiceKey {
                service: codepuppy_account::ServiceAt {
                    provider: own_model.provider_id.clone(),
                    address: String::from("https://lab.example.test/v1"),
                },
                api_key: codepuppy_contracts::primitives::Redacted::new(String::from("sk-lab-user")),
            })
            .unwrap();
        host.edit_custom_providers(CustomProviderEdit::Add(CustomProviderEntryV1 {
            provider_id: own_model.provider_id.clone(),
            display_name: String::from("Lab"),
            protocol: ProviderProtocol::OpenAiCompatible,
            base_url: String::from("https://lab.example.test/v1"),
            models: vec![CustomModelEntryV1 { id: own_model.model_id.clone(), image_input: false }],
            enabled: true,
            has_credential: true,
        }))
        .unwrap();
        rest(&host);
        switch_account_now(&host, Some("acct_a"));
        assert!(!crate::bindings::account::facts(&account.snapshot()).verified);

        // Start explicit-BYOK X; X finishes in engine inbox before ledger follows it, while 自动 Y becomes due.
        host.automation_action(window, AutomationAction::RunNow(x_id.clone())).unwrap();
        drive(&host, "X running", runs_now);
        let x_run = only_run(&host);
        world.inbox().finish(&x_run, completed());
        world.clock.advance_millis(HOUR);
        rest(&host);

        let x_settled = runs(&host).into_iter().find(|r| r.automation == x_id).unwrap();
        assert_eq!(x_settled.phase, RunPhase::Succeeded { report: report() }, "X must still be followed to completion");
        let (runs_started, posts, jobs_stopped, plans_left) = (
            world.inbox().counts().0,
            world.inbox().stages.load(Ordering::SeqCst),
            world.cloud.stopped.lock().unwrap().len(),
            tasks(&host).len(),
        );
        assert_eq!(
            (runs_started, posts, jobs_stopped, plans_left),
            (1, 1, 0, 2),
            "following X must NOT bypass balance wait and start 自动 Y on user's own key"
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn c1_3_waiting_run_whose_account_switches_before_engine_lease_stays_waiting_and_sends_nothing() {
        let world = World::new("c1-3-lease-account").with_hourly();
        let second_id = AutomationId::new("auto_second").unwrap();
        let host = world.start();
        let (window, _rt) = open(&host);
        host.upsert_automation(AutomationTask {
            id: second_id.clone(),
            name: String::from("第二项"),
            ..world.hourly()
        })
        .unwrap();
        switch_account_now(&host, Some("acct_a"));
        rest(&host);

        host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
        drive(&host, "first run under A", runs_now);
        let first = only_run(&host);
        host.automation_action(window, AutomationAction::RunNow(second_id.clone())).unwrap();
        drive(&host, "second queued under A", |host| runs(host).len() == 2);
        assert_eq!(runs(&host).iter().find(|r| r.automation == second_id).unwrap().phase, RunPhase::Queued);

        // Hold PendingStage disk write while second run is being promoted, then switch to acct_b before stage().
        let (entered, release) = world.disk.hold_next_pending_stage();
        world.inbox().finish(&first, completed());
        world.pass(FOLLOW_EVERY);
        let deadline = Instant::now() + PATIENCE;
        while !*entered.0.lock().unwrap() {
            assert!(Instant::now() < deadline, "PendingStage write was not reached");
            host.poll_automation_schedule();
            host.poll_background();
            std::thread::sleep(Duration::from_millis(1));
        }
        switch_account_now(&host, Some("acct_b"));
        release.send(()).unwrap();
        rest(&host);

        let second_run = runs(&host).into_iter().find(|r| r.automation == second_id).unwrap();
        let (runs_started, posts, jobs_stopped, plans_left) = (
            world.inbox().counts().0,
            world.inbox().stages.load(Ordering::SeqCst),
            world.cloud.stopped.lock().unwrap().len(),
            tasks(&host).len(),
        );
        assert_eq!(
            (runs_started, posts, jobs_stopped, plans_left),
            (1, 1, 0, 2),
            "nothing may be staged into acct_b's engine for a run claimed by acct_a"
        );
        assert!(second_run.phase.is_waiting() && !second_run.was_accepted, "{second_run:?}");

        // Once acct_a returns, its waiting run starts cleanly.
        switch_account_now(&host, Some("acct_a"));
        drive(&host, "second starts once acct_a returns", |host| {
            runs(host).iter().any(|r| r.automation == second_id && matches!(r.phase, RunPhase::Running { .. }))
        });
        assert_eq!(world.inbox().counts().0, 2);
        host.shutdown(PATIENCE);
    }

    #[test]
    fn c1_4_pause_all_persists_wish_before_cloud_patch_and_rolls_back_on_refusal() {
        use codepuppy_automation::{CloudOwner, CloudPlace};
        use codepuppy_contracts::entities::CloudScheduleId;

        let world = World::new("c1-4-pause-wish").with_hourly();
        let y_id = AutomationId::new("auto_y").unwrap();
        let cloud_id = AutomationId::new("auto_cloud").unwrap();
        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);

        host.upsert_automation(AutomationTask { id: y_id.clone(), name: String::from("排队项"), ..world.hourly() })
            .unwrap();
        host.upsert_automation(AutomationTask {
            id: cloud_id.clone(), name: String::from("云端项"), ..world.hourly()
        })
        .unwrap();
        host.core
            .borrow_mut()
            .automation_inline(|h, ids, clock| {
                h.in_ledger(ids, clock, |service, ctx| {
                    service.move_task(
                        &cloud_id,
                        Some(CloudPlace {
                            schedule: CloudScheduleId::new("sch_1").unwrap(),
                            owner: CloudOwner {
                                account: AccountId::new("acct_a").unwrap(),
                                name: String::from("acct_a"),
                            },
                            enabled: true,
                            next_due: None,
                            stopped_by: None,
                            was_due: false,
                            wish: None,
                        }),
                        ctx,
                    )
                })
            })
            .unwrap();

        // X is running and Y is queued while cloud schedule sch_1 is enabled.
        host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
        drive(&host, "X running", runs_now);
        let x_run = only_run(&host);
        host.automation_action(window, AutomationAction::RunNow(y_id.clone())).unwrap();
        drive(&host, "Y queued", |host| runs(host).len() == 2);

        // 1. Pause-all while cloud PATCH is held, then refused with 429: Y must NOT start while PATCH is in flight,
        //    and refusal must take back the pause wish and report why.
        let (patch_entered, release_patch) = world.cloud.hold_next_schedule_change();
        host.core.borrow_mut().pause_automations(window, true).unwrap();
        let deadline = Instant::now() + PATIENCE;
        while !*patch_entered.0.lock().unwrap() {
            assert!(Instant::now() < deadline, "PATCH did not start");
            host.poll_background();
            std::thread::sleep(Duration::from_millis(1));
        }

        world.inbox().finish(&x_run, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "X settled while PATCH in flight", |host| {
            runs(host).iter().any(|r| r.automation == hourly() && r.phase.is_terminal())
        });
        assert_eq!(
            world.inbox().counts().0,
            1,
            "persisted pause wish must stop queued Y from starting while cloud PATCH is in flight"
        );

        release_patch.send(Err(CloudFailure::RateLimited)).unwrap();
        let deadline = Instant::now() + PATIENCE;
        while host.pending_background_jobs() > 0 {
            assert!(Instant::now() < deadline, "refused PATCH did not settle");
            host.poll_background();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!host.automation_snapshot().unwrap().paused, "refused cloud PATCH must take back the pause wish");
        assert!(host.job_error(window).is_some(), "page must be told why pause was refused");

        // 2. Second pause-all succeeds: paused is committed, waiting Y is cancelled, still 1 run started total.
        host.core.borrow_mut().pause_automations(window, true).unwrap();
        rest(&host);
        let y_after = runs(&host).into_iter().find(|r| r.automation == y_id).unwrap();
        let (runs_started, posts, jobs_stopped, plans_left) = (
            world.inbox().counts().0,
            world.cloud.schedule_changes.load(Ordering::SeqCst),
            world.cloud.stopped.lock().unwrap().len(),
            tasks(&host).len(),
        );
        assert!(host.automation_snapshot().unwrap().paused);
        assert_eq!(y_after.phase, RunPhase::Cancelled);
        assert_eq!((runs_started, posts, jobs_stopped, plans_left), (1, 2, 0, 3));
        host.shutdown(PATIENCE);
    }

    #[test]
    fn c1_5_page_shows_domain_wait_reason_for_account_balance_and_queue() {
        let world = World::new("c1-5-wait-words").with_hourly();
        let second_id = AutomationId::new("auto_wait_words").unwrap();
        let host = world.start();
        let (window, mut rt) = open(&host);
        host.upsert_automation(AutomationTask {
            id: second_id.clone(),
            name: String::from("等待原因"),
            ..world.hourly()
        })
        .unwrap();
        switch_account_now(&host, Some("acct_a"));
        rest(&host);

        host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
        drive(&host, "first running", runs_now);
        let first = only_run(&host);
        host.automation_action(window, AutomationAction::RunNow(second_id.clone())).unwrap();
        drive(&host, "second queued", |host| runs(host).len() == 2);

        press(&mut rt, &crate::bindings::sidebar::task_key(&second_id));
        assert_eq!(drawn(&mut rt, "automation/run-0-result").as_deref(), Some("等前面的任务结束"));

        // Switch to acct_b and let first run finish: second run now waits specifically for acct_a, not an earlier run!
        switch_account_now(&host, Some("acct_b"));
        world.inbox().finish(&first, completed());
        world.pass(FOLLOW_EVERY);
        rest(&host);
        let (runs_started, posts, jobs_stopped, plans_left) = (
            world.inbox().counts().0,
            world.inbox().stages.load(Ordering::SeqCst),
            world.cloud.stopped.lock().unwrap().len(),
            tasks(&host).len(),
        );
        assert_eq!((runs_started, posts, jobs_stopped, plans_left), (1, 1, 0, 2));
        assert_eq!(
            drawn(&mut rt, "automation/run-0-result").as_deref(),
            Some("等待原账号重新登录后再运行"),
            "page must show that the waiting run waits for the account that claimed it"
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn c1_6_automatic_plan_page_shows_current_payer_while_ledger_keeps_none() {
        use codepuppy_account::AccountStatusV1;

        let own_model =
            EngineModelRef { provider_id: ProviderId::new("lab").unwrap(), model_id: ModelId::new("lab-1").unwrap() };
        let platform_model = EngineModelRef {
            provider_id: ProviderId::new("codepuppy").unwrap(),
            model_id: ModelId::new("deepseek-v4-flash").unwrap(),
        };
        let world = World::new("c1-6-auto-payer-page").without_default_model().with_platform_catalog();
        *world.inbox().registered_models.lock().unwrap() = vec![platform_model, own_model.clone()];
        let host = world.start();
        let (_window, mut rt) = open(&host);

        switch_account_now(&host, Some("acct_a"));
        let account = host.account_service().unwrap();
        let with_credit = AccountStatusV1::decode(
            br#"{"schema_version":1,"account":{"suspended":false,"plan":{"status":"active","tier":"member"},"wallet":{"balance_fen":100000,"available_fen":100000},"admission":{"ok":true}}}"#,
        )
        .unwrap();
        account
            .apply(codepuppy_account::Command::RecordAccountStatus {
                expected_epoch: account.snapshot().epoch,
                status: with_credit,
            })
            .unwrap();
        account
            .apply(codepuppy_account::Command::SetServiceKey {
                service: codepuppy_account::ServiceAt {
                    provider: own_model.provider_id.clone(),
                    address: String::from("https://lab.example.test/v1"),
                },
                api_key: codepuppy_contracts::primitives::Redacted::new(String::from("sk-lab-user")),
            })
            .unwrap();
        host.edit_custom_providers(CustomProviderEdit::Add(CustomProviderEntryV1 {
            provider_id: own_model.provider_id.clone(),
            display_name: String::from("Lab"),
            protocol: ProviderProtocol::OpenAiCompatible,
            base_url: String::from("https://lab.example.test/v1"),
            models: vec![CustomModelEntryV1 { id: own_model.model_id.clone(), image_input: false }],
            enabled: true,
            has_credential: true,
        }))
        .unwrap();
        host.account_changed();
        rest(&host);

        type_into(&mut rt, SENTENCE, "每天早上 9 点，整理今日笔记");
        press(&mut rt, "automation/new-create");
        drive(&host, "task created", |host| !tasks(host).is_empty());
        let id = tasks(&host)[0].id.clone();
        press(&mut rt, "automation/tab#2");
        assert!(
            rt.elements().iter().any(|e| e.text.as_deref() == Some(&said(Message::AutomationLocalHintQuota))),
            "with platform credit, 自动 plan shows platform quota payer"
        );

        // Exhaust credit while own key remains: page must now say user's own key pays, while ledger keeps None.
        let no_credit = AccountStatusV1::decode(
            br#"{"schema_version":1,"account":{"suspended":false,"plan":{"status":"none","tier":"free"},"wallet":{"balance_fen":-1,"available_fen":-1},"admission":{"ok":false}}}"#,
        )
        .unwrap();
        account
            .apply(codepuppy_account::Command::RecordAccountStatus {
                expected_epoch: account.snapshot().epoch,
                status: no_credit,
            })
            .unwrap();
        host.account_changed();
        rest(&host);
        redraw(&mut rt);

        let (runs_started, posts, jobs_stopped, plans_left) = (
            world.inbox().counts().0,
            world.inbox().stages.load(Ordering::SeqCst),
            world.cloud.stopped.lock().unwrap().len(),
            tasks(&host).len(),
        );
        assert_eq!((runs_started, posts, jobs_stopped, plans_left), (0, 0, 0, 1));
        assert_eq!(host.core.borrow().automation.view().service().unwrap().options(&id).model, None);
        assert!(
            rt.elements().iter().any(|e| e.text.as_deref() == Some(&said(Message::AutomationLocalHint)))
                && !rt.elements().iter().any(|e| e.text.as_deref() == Some(&said(Message::AutomationLocalHintQuota))),
            "without platform credit and with own key, 自动 plan page must show local own-key hint instead of quota hint"
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn c2_7_run_with_cloud_job_stays_undecided_across_sign_out_and_account_switch() {
        let world = World::new("c2-7-cloud-job-undecided").with_hourly();
        let host = world.start_for_schedule();
        switch_account_now(&host, Some("acct_a"));
        rest(&host);

        world.clock.advance_millis(HOUR);
        drive(&host, "run under acct_a", runs_now);
        let run = only_run(&host);
        world.cloud.accepts(job("job_9"));
        let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
        host.cloud_dispatch(&call).unwrap();
        world.cloud.moves(job("job_9"), "running");
        let running = LinkedCloudJob { job: job("job_9"), state: CloudJobState::Running, steps: None };
        host.automation_cloud_job(&run.staged.session_id, running).unwrap();
        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        rest(&host);
        assert!(!only_run(&host).phase.is_terminal(), "local turn ended, cloud job_9 still running");

        // Sign out, then switch to acct_b: job_9 cannot be asked right now and must stay undecided (NOT Succeeded).
        for who in [None, Some("acct_b")] {
            switch_account_now(&host, who);
            world.pass(FOLLOW_EVERY);
            rest(&host);
            assert!(
                !only_run(&host).phase.is_terminal(),
                "run with active cloud job_9 must stay undecided under {who:?}, got {:?}",
                only_run(&host).phase
            );
        }

        let (runs_started, posts, jobs_stopped, plans_left) = (
            world.inbox().counts().0,
            world.inbox().stages.load(Ordering::SeqCst),
            world.cloud.stopped.lock().unwrap().len(),
            tasks(&host).len(),
        );
        assert_eq!((runs_started, posts, jobs_stopped, plans_left), (1, 1, 0, 1));

        // When acct_a returns and job_9 completes, the run settles cleanly.
        switch_account_now(&host, Some("acct_a"));
        world.cloud.moves(job("job_9"), "completed");
        world.pass(CLOUD_EVERY);
        drive(&host, "job_9 completed", |host| only_run(host).cloud_jobs[0].state == CloudJobState::Completed);
        // Whoever looked meanwhile looks again only after its time, which passes for it from then on.
        rest(&host);
        world.pass(FOLLOW_EVERY);
        drive(&host, "run settled", has_ended);
        assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
    }

    fn hold_automation_lane(host: &DesktopHost) -> std::sync::mpsc::Sender<()> {
        let entered = Arc::new((Mutex::new(false), Condvar::new()));
        let entered_in = Arc::clone(&entered);
        let (tx, rx) = std::sync::mpsc::channel();
        host.core
            .borrow_mut()
            .automation_job(AutomationJob::unasked(move |_, _, _| {
                *entered_in.0.lock().unwrap() = true;
                entered_in.1.notify_all();
                rx.recv_timeout(PATIENCE).expect("automation lane hold timed out");
                Ok(())
            }))
            .unwrap();
        let (lock, cvar) = &*entered;
        let guard = lock.lock().unwrap();
        let (_guard, waited) = cvar.wait_timeout_while(guard, PATIENCE, |in_lane| !*in_lane).unwrap();
        assert!(!waited.timed_out(), "automation lane hold never started");
        tx
    }

    fn seed_cloud_task(host: &DesktopHost, id: &AutomationId, schedule_id: &str, account: &str, enabled: bool) {
        use codepuppy_automation::{CloudOwner, CloudPlace};
        use codepuppy_contracts::entities::CloudScheduleId;

        let anchor = host.core.borrow().kernel.clock.now_utc();
        host.upsert_automation(AutomationTask {
            id: id.clone(),
            name: String::from("云端项"),
            prompt: String::from("检查"),
            enabled,
            schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
            catch_up: CatchUpPolicy::default(),
            anchor,
            next_due: None,
        })
        .unwrap();
        host.core
            .borrow_mut()
            .automation_inline(|h, ids, clock| {
                h.in_ledger(ids, clock, |service, ctx| {
                    service.move_task(
                        id,
                        Some(CloudPlace {
                            schedule: CloudScheduleId::new(schedule_id).unwrap(),
                            owner: CloudOwner { account: AccountId::new(account).unwrap(), name: account.to_owned() },
                            enabled,
                            next_due: None,
                            stopped_by: None,
                            was_due: false,
                            wish: None,
                        }),
                        ctx,
                    )
                })
            })
            .unwrap();
    }

    #[test]
    fn a_1_turning_off_cloud_plan_reaches_cloud_across_local_engine_replacement() {
        let world = World::new("a1-turn-across-engine");
        let cloud_id = AutomationId::new("auto_cloud").unwrap();
        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        seed_cloud_task(&host, &cloud_id, "sch_1", "acct_a", true);

        let (engine, gen1) = chat_turn(&host, "ses_1");
        engine.work_settled(&session("ses_1"));

        let release = hold_automation_lane(&host);
        host.automation_action(window, AutomationAction::SetEnabled { id: cloud_id.clone(), enabled: false }).unwrap();

        // Replace local engine generation while pre_write waits on LaneName::Automation.
        world.engines.crash();
        let (engine2, gen2) = chat_turn(&host, "ses_2");
        engine2.work_settled(&session("ses_2"));
        let deadline = Instant::now() + PATIENCE;
        while host.core.borrow().server.generation() == gen1 {
            assert!(Instant::now() < deadline, "server generation did not advance");
            host.poll_background();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(gen2 > gen1);

        release.send(()).unwrap();
        rest(&host);
        assert_eq!(world.cloud.schedule_changes.load(Ordering::SeqCst), 1);
        host.shutdown(PATIENCE);
    }

    #[test]
    fn a_2_bring_home_settlement_never_turns_account_a_plan_into_local_task_of_account_b() {
        let world = World::new("a2-bring-home-account");
        let cloud_id = AutomationId::new("auto_cloud").unwrap();
        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        seed_cloud_task(&host, &cloud_id, "sch_1", "acct_a", true);

        let (del_entered, release_del) = world.cloud.hold_next_schedule_end();
        host.automation_action(
            window,
            AutomationAction::Set { id: Some(cloud_id.clone()), setting: feature_automation::Setting::InCloud(false) },
        )
        .unwrap();
        let deadline = Instant::now() + PATIENCE;
        while !*del_entered.0.lock().unwrap() {
            assert!(Instant::now() < deadline, "ScheduleEnd never started");
            host.poll_background();
            std::thread::sleep(Duration::from_millis(1));
        }

        // Hold LaneName::Automation BEFORE releasing ScheduleEnd so cloud_work settles under acct_a
        // (clearing `in_flight_task_wishes`? No: `in_flight_task_wishes` clears in `finish.settled`, while
        // `kernel.lanes.automation` now has 2 jobs: the hold + `finish`!), then switch to acct_b before `finish` runs!
        let release_lane = hold_automation_lane(&host);
        release_del.send(()).unwrap();
        let deadline = Instant::now() + PATIENCE;
        while {
            let mut core = host.core.borrow_mut();
            core.kernel.lane(LaneName::Cloud).pending() > 0 || core.kernel.lane(LaneName::Automation).pending() < 2
        } {
            assert!(Instant::now() < deadline, "cloud_work did not queue finish onto automation lane");
            host.poll_background();
            std::thread::sleep(Duration::from_millis(1));
        }
        switch_account_now(&host, Some("acct_b"));
        release_lane.send(()).unwrap();
        rest(&host);

        let loaded = codepuppy_automation::AutomationService::load(&world.disk).unwrap();
        let still_cloud_of_a = loaded.cloud_place(&cloud_id).is_some_and(|p| p.owner.account.as_str() == "acct_a");
        let local_due = loaded.task(&cloud_id).unwrap().next_due;
        assert_eq!((still_cloud_of_a, local_due), (true, None));
        host.shutdown(PATIENCE);
    }

    #[test]
    fn b_1_turning_on_plan_marked_gone_in_ledger_before_view_sync_recreates_it_once() {
        let world = World::new("b1-recreate-gone-single-decision");
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(Vec::new()));
        let cloud_id = AutomationId::new("auto_cloud").unwrap();
        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        seed_cloud_task(&host, &cloud_id, "sch_1", "acct_a", false);

        // Background worker marks sch_1 GONE in live ledger BEFORE UI thread polls the receipt into AutomationView.
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        host.core
            .borrow_mut()
            .automation_job(AutomationJob::unasked(move |h, ids, clock| {
                h.in_ledger(ids, clock, |s, c| {
                    s.cloud_has(&AccountId::new("acct_a").unwrap(), &[], c);
                    Ok(())
                })?;
                done_tx.send(()).unwrap();
                Ok(())
            }))
            .unwrap();
        done_rx.recv_timeout(PATIENCE).unwrap();
        assert!(!host.core.borrow().automation.view().service().unwrap().cloud_place(&cloud_id).unwrap().is_gone());

        host.automation_action(window, AutomationAction::SetEnabled { id: cloud_id.clone(), enabled: true }).unwrap();
        rest(&host);
        assert_eq!(
            (world.cloud.schedule_makes.load(Ordering::SeqCst), host.job_error(window).map(|e| format!("{e:?}"))),
            (1, None)
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn d_1_ambiguous_pause_all_keeps_pause_wish_so_waiting_runs_do_not_start() {
        let world = World::new("d1-pause-unknown-keeps-wish").with_hourly();
        let y_id = AutomationId::new("auto_y").unwrap();
        let cloud_id = AutomationId::new("auto_cloud").unwrap();
        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        host.upsert_automation(AutomationTask { id: y_id.clone(), name: String::from("排队项"), ..world.hourly() })
            .unwrap();
        seed_cloud_task(&host, &cloud_id, "sch_1", "acct_a", true);

        host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
        drive(&host, "X running", runs_now);
        let x_run = only_run(&host);
        host.automation_action(window, AutomationAction::RunNow(y_id)).unwrap();
        drive(&host, "Y queued", |host| runs(host).len() == 2);

        world.cloud.schedule_change_ambiguous.store(true, Ordering::SeqCst);
        *world.cloud.schedules_override.lock().unwrap() = Some(Err(false));
        host.core.borrow_mut().pause_automations(window, true).unwrap();
        rest(&host);

        world.inbox().finish(&x_run, completed());
        world.pass(FOLLOW_EVERY);
        rest(&host);
        let acct = AccountId::new("acct_a").unwrap();
        let loaded = codepuppy_automation::AutomationService::load(&world.disk).unwrap();
        assert_eq!((loaded.pause_wish_of(&acct), world.inbox().counts().0), (Some(true), 1));
        host.shutdown(PATIENCE);
    }

    #[test]
    fn e_1_bring_home_persists_newly_discovered_run_ids_before_deleting_cloud_schedule() {
        use codepuppy_automation::CloudTaskWish;

        let world = World::new("e1-persist-runs-before-delete");
        let id_now = AutomationId::new("auto_home_now").unwrap();
        let id_rec = AutomationId::new("auto_home_rec").unwrap();
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(vec![
            serde_json::json!({
                "id": "sch_1", "name": "一", "cron": "0 9 * * *", "tz": "UTC+08:00",
                "envelope": { "schema_version": 1, "idempotency_key": "cp-1", "autonomy": "pipeline",
                              "kind": "research", "input": { "question": "检查" } },
                "enabled": true, "next_fire_at": 1_784_700_000_000_i64, "last_job_id": null,
                "consecutive_failures": 0, "disabled_reason": null, "created_at": 1, "updated_at": 1,
            }),
            serde_json::json!({
                "id": "sch_2", "name": "二", "cron": "0 9 * * *", "tz": "UTC+08:00",
                "envelope": { "schema_version": 1, "idempotency_key": "cp-2", "autonomy": "pipeline",
                              "kind": "research", "input": { "question": "检查" } },
                "enabled": true, "next_fire_at": 1_784_700_000_000_i64, "last_job_id": null,
                "consecutive_failures": 0, "disabled_reason": null, "created_at": 1, "updated_at": 1,
            }),
        ]));
        *world.cloud.fired_override.lock().unwrap() =
            Some(Ok(vec![(String::from("sch_1"), String::from("job_new_1"), 1_765_000_010_000)]));
        world.cloud.moves(job("job_new_1"), "running");
        world.cloud.moves(job("job_new_2"), "running");

        let on_disk_at_delete: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
        let seen = Arc::clone(&on_disk_at_delete);
        let disk = world.disk.clone();
        *world.cloud.on_schedule_end.lock().unwrap() = Some(Box::new(move || {
            let loaded = codepuppy_automation::AutomationService::load(&disk).unwrap();
            let ids: Vec<String> = ["job_new_1", "job_new_2"]
                .into_iter()
                .filter(|j| loaded.cloud_run(&CloudJobId::new(*j).unwrap()).is_some())
                .map(str::to_owned)
                .collect();
            seen.lock().unwrap().push(ids);
        }));

        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        seed_cloud_task(&host, &id_now, "sch_1", "acct_a", true);
        seed_cloud_task(&host, &id_rec, "sch_2", "acct_a", true);

        // 1. Immediate BringHome path.
        host.automation_action(
            window,
            AutomationAction::Set { id: Some(id_now), setting: feature_automation::Setting::InCloud(false) },
        )
        .unwrap();
        rest(&host);

        // 2. Recovery BringHome path (`look()`).
        host.core
            .borrow_mut()
            .automation_inline(|h, ids, clock| {
                h.in_ledger(ids, clock, |s, c| {
                    s.begin_bring_home(&id_rec, Some(&AccountId::new("acct_a").unwrap()), c).map(|_| ())
                })
            })
            .unwrap();
        assert_eq!(
            codepuppy_automation::AutomationService::load(&world.disk)
                .unwrap()
                .cloud_place(&id_rec)
                .and_then(|p| p.wish.clone()),
            Some(CloudTaskWish::BringHome)
        );
        *world.cloud.fired_override.lock().unwrap() =
            Some(Ok(vec![(String::from("sch_2"), String::from("job_new_2"), 1_765_000_020_000)]));
        host.core.borrow().automation.view().look_at_schedules_now();
        host.core.borrow_mut().follow_cloud_schedules();
        rest(&host);

        let snapshots = on_disk_at_delete.lock().unwrap().clone();
        assert_eq!(
            snapshots,
            vec![vec![String::from("job_new_1")], vec![String::from("job_new_1"), String::from("job_new_2")],]
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn e_2_orphan_teardown_keeps_pending_entry_when_fired_jobs_lookup_fails() {
        let world = World::new("e2-orphan-fired-jobs-failure").with_hourly();
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(Vec::new()));
        *world.cloud.fired_override.lock().unwrap() = Some(Err(false));
        let disk = world.disk.clone();
        *world.cloud.on_schedule_make.lock().unwrap() = Some(Box::new(move || {
            disk.fail_next_write.store(true, Ordering::SeqCst);
        }));

        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);

        host.automation_action(
            window,
            AutomationAction::Set { id: Some(hourly()), setting: feature_automation::Setting::InCloud(true) },
        )
        .unwrap();
        rest(&host);

        let loaded = codepuppy_automation::AutomationService::load(&world.disk).unwrap();
        assert_eq!(
            (world.cloud.schedule_deletes.load(Ordering::SeqCst), loaded.pending_cloud_schedules().len()),
            (0, 1)
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn p1_1_run_now_starts_while_move_to_cloud_is_open_and_scheduled_slot_still_holds() {
        let world = World::new("p1-1-move-open-run-now");
        let daily_id = AutomationId::new("auto_daily").unwrap();
        let host = world.start();
        let (window, mut rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        let anchor = host.core.borrow().kernel.clock.now_utc();
        host.upsert_automation(AutomationTask {
            id: daily_id.clone(),
            name: String::from("晨报"),
            prompt: String::from("汇总"),
            enabled: true,
            schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
            catch_up: CatchUpPolicy::RunOnceOnWake,
            anchor,
            next_due: None,
        })
        .unwrap();

        // Advance to 08:59:50 (10s before the 09:00:00 scheduled slot) and start MoveToCloud with unknown answer.
        world.clock.advance_millis(69_190_000);
        *world.cloud.schedules_override.lock().unwrap() = Some(Err(false));
        host.automation_action(
            window,
            AutomationAction::Set { id: Some(daily_id.clone()), setting: feature_automation::Setting::InCloud(true) },
        )
        .unwrap();
        rest(&host);
        assert!(
            codepuppy_automation::AutomationService::load(&world.disk).unwrap().is_moving_to_cloud(&daily_id),
            "move wish must stay open while cloud answer is unknown"
        );

        // User presses "Run now" while MoveToCloud is open: it starts as its own operation (not queued behind nothing).
        host.automation_action(window, AutomationAction::RunNow(daily_id)).unwrap();
        rest(&host);
        let started_before_nine = world.inbox().counts().0;
        let run_result_before = drawn(&mut rt, "automation/run-0-result");
        if runs_now(&host) {
            let active = only_run(&host);
            world.inbox().finish(&active, completed());
            world.pass(FOLLOW_EVERY);
            rest(&host);
        }

        // Clock crosses 09:00:00 while MoveToCloud is still open: the 09:00 scheduled slot still does NOT start.
        world.clock.advance_millis(20_000);
        rest(&host);
        assert_eq!(
            (started_before_nine, world.inbox().counts().0, runs(&host).len()),
            (1, 1, 1),
            "run_result_before={run_result_before:?}"
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn p1_2_run_now_after_open_pause_all_starts_and_survives_confirmation_while_older_waiting_cancels() {
        let world = World::new("p1-2-pause-open-run-now").with_hourly();
        let old_id = AutomationId::new("auto_old").unwrap();
        let new_id = AutomationId::new("auto_new").unwrap();
        let after_queued_id = AutomationId::new("auto_after_queued").unwrap();
        let cloud_id = AutomationId::new("auto_cloud").unwrap();
        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        for (id, name) in [(&old_id, "暂停前排队"), (&new_id, "暂停后即跑"), (&after_queued_id, "暂停后排队")]
        {
            host.upsert_automation(AutomationTask { id: id.clone(), name: String::from(name), ..world.hourly() })
                .unwrap();
        }
        seed_cloud_task(&host, &cloud_id, "sch_1", "acct_a", true);

        // Start X (`hourly`) and queue `old_id` BEFORE pressing "Pause all".
        host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
        drive(&host, "X running", runs_now);
        let x_run = only_run(&host);
        host.automation_action(window, AutomationAction::RunNow(old_id.clone())).unwrap();
        drive(&host, "old_id queued", |host| runs(host).len() == 2);

        // Press "Pause all" with unknown cloud answer -> `pause_wish: Some(true)` stays open on disk.
        world.cloud.schedule_change_ambiguous.store(true, Ordering::SeqCst);
        *world.cloud.schedules_override.lock().unwrap() = Some(Err(false));
        host.core.borrow_mut().pause_automations(window, true).unwrap();
        rest(&host);

        // X finishes: `old_id` (from before the pause press) stays held.
        world.inbox().finish(&x_run, completed());
        world.pass(FOLLOW_EVERY);
        rest(&host);
        assert_eq!(world.inbox().counts().0, 1);

        // User presses "Run now" on `new_id` (and `after_queued_id`) AFTER "Pause all": `new_id` starts immediately!
        host.automation_action(window, AutomationAction::RunNow(new_id.clone())).unwrap();
        rest(&host);
        let started_while_pause_open = world.inbox().counts().0;
        host.automation_action(window, AutomationAction::RunNow(after_queued_id.clone())).unwrap();
        rest(&host);

        // Cloud now confirms the pause: `old_id` is cancelled, while `new_id` and `after_queued_id` go on!
        world.cloud.schedule_change_ambiguous.store(false, Ordering::SeqCst);
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(vec![serde_json::json!({
            "id": "sch_1", "name": "云端项", "cron": "0 9 * * *", "tz": "UTC+08:00",
            "envelope": { "schema_version": 1, "idempotency_key": "cp-cloud", "autonomy": "pipeline",
                          "kind": "research", "input": { "question": "检查" } },
            "enabled": true, "next_fire_at": 1_784_700_000_000_i64, "last_job_id": null,
            "consecutive_failures": 0, "disabled_reason": null, "created_at": 1, "updated_at": 1,
        })]));
        host.core.borrow().automation.view().look_at_schedules_now();
        host.core.borrow_mut().follow_cloud_schedules();
        rest(&host);

        for _ in 0..2 {
            if let Some(active) = runs(&host).into_iter().find(|r| r.phase.is_sent()) {
                world.inbox().finish(&active, completed());
                world.pass(FOLLOW_EVERY);
                rest(&host);
            }
        }

        let phase_of =
            |target: &AutomationId| runs(&host).into_iter().find(|r| &r.automation == target).map(|r| r.phase);
        assert_eq!(
            (
                started_while_pause_open,
                world.inbox().counts().0,
                phase_of(&old_id),
                phase_of(&new_id),
                phase_of(&after_queued_id),
            ),
            (
                2,
                3,
                Some(RunPhase::Cancelled),
                Some(RunPhase::Succeeded { report: report() }),
                Some(RunPhase::Succeeded { report: report() }),
            )
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn p2_1_open_wishes_hide_unkept_next_time_and_show_pending_wish_on_page_and_sidebar() {
        let world = World::new("p2-1-open-wishes-page-words");
        let move_id = AutomationId::new("auto_move").unwrap();
        let home_id = AutomationId::new("auto_home").unwrap();
        let rem_id = AutomationId::new("auto_rem").unwrap();
        let host = world.start();
        let (window, mut rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        let anchor = host.core.borrow().kernel.clock.now_utc();
        host.upsert_automation(AutomationTask {
            id: move_id.clone(),
            name: String::from("本地迁云"),
            prompt: String::from("汇总"),
            enabled: true,
            schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
            catch_up: CatchUpPolicy::SkipMissed,
            anchor,
            next_due: None,
        })
        .unwrap();
        seed_cloud_task(&host, &home_id, "sch_home", "acct_a", true);
        seed_cloud_task(&host, &rem_id, "sch_rem", "acct_a", true);

        let side_detail = |host: &DesktopHost, id: &AutomationId| {
            let core = host.core.borrow();
            let list = core.automation_side(core.windows.get(&window).unwrap(), &core.settings.shared_snapshot()).list;
            let feature_automation::SideList::Tasks(rows) = list else { panic!("{list:?}") };
            rows.into_iter().find(|r| &r.id == id).unwrap().detail
        };
        let summary_next = |host: &DesktopHost, id: &AutomationId| {
            let core = host.core.borrow();
            let now = core.kernel.clock.now_utc();
            core.automation.view().summary().unwrap().task(id).unwrap().next_run(now)
        };

        // 1. Open `MoveToCloud` wish (answer unknown): must hide local 09:00 next time and show "待确认".
        *world.cloud.schedules_override.lock().unwrap() = Some(Err(false));
        host.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(move_id.clone()));
        host.automation_action(
            window,
            AutomationAction::Set { id: Some(move_id.clone()), setting: feature_automation::Setting::InCloud(true) },
        )
        .unwrap();
        rest(&host);
        let moving =
            (summary_next(&host, &move_id), drawn(&mut rt, "automation/next-run"), side_detail(&host, &move_id));

        // 2. Open `BringHome` wish (answer unknown): must show "待确认" on page and sidebar (not "—").
        world.cloud.schedule_end_ambiguous.store(true, Ordering::SeqCst);
        host.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(home_id.clone()));
        host.automation_action(
            window,
            AutomationAction::Set { id: Some(home_id.clone()), setting: feature_automation::Setting::InCloud(false) },
        )
        .unwrap();
        rest(&host);
        let bringing_home =
            (summary_next(&host, &home_id), drawn(&mut rt, "automation/next-run"), side_detail(&host, &home_id));

        // 3. Open `Remove` wish (active job still cancelling): must show "正在停止" on page and sidebar.
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(vec![serde_json::json!({
            "id": "sch_rem", "name": "云端移除", "cron": "0 9 * * *", "tz": "UTC+08:00",
            "envelope": { "schema_version": 1, "idempotency_key": "cp-rem", "autonomy": "pipeline",
                          "kind": "research", "input": { "question": "检查" } },
            "enabled": true, "next_fire_at": 1_784_700_000_000_i64, "last_job_id": null,
            "consecutive_failures": 0, "disabled_reason": null, "created_at": 1, "updated_at": 1,
        })]));
        *world.cloud.fired_override.lock().unwrap() =
            Some(Ok(vec![(String::from("sch_rem"), String::from("job_rem"), 1_765_000_010_000)]));
        world.cloud.moves(job("job_rem"), "running");
        host.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(rem_id.clone()));
        host.automation_action(window, AutomationAction::Delete(rem_id.clone())).unwrap();
        rest(&host);
        let removing =
            (summary_next(&host, &rem_id), drawn(&mut rt, "automation/next-run"), side_detail(&host, &rem_id));

        // 4. Open `PauseAll(true)` and `PauseAll(false)` wishes (answers unknown): never a next time, never "—".
        let local_id = AutomationId::new("auto_pause_local").unwrap();
        let pause_cloud_id = AutomationId::new("auto_pause_cloud").unwrap();
        host.upsert_automation(AutomationTask {
            id: local_id.clone(),
            name: String::from("本地暂停项"),
            prompt: String::from("检查"),
            enabled: true,
            schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
            catch_up: CatchUpPolicy::SkipMissed,
            anchor,
            next_due: None,
        })
        .unwrap();
        seed_cloud_task(&host, &pause_cloud_id, "sch_pause", "acct_a", true);
        world.cloud.schedule_change_ambiguous.store(true, Ordering::SeqCst);
        *world.cloud.schedules_override.lock().unwrap() = Some(Err(false));
        host.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(local_id.clone()));
        host.core.borrow_mut().pause_automations(window, true).unwrap();
        rest(&host);
        let pausing =
            (summary_next(&host, &local_id), drawn(&mut rt, "automation/next-run"), side_detail(&host, &local_id));

        // Paused, and then resumed with an unknown cloud answer.
        for is_paused in [true, false] {
            world.cloud.schedule_change_ambiguous.store(!is_paused, Ordering::SeqCst);
            host.core.borrow_mut().pause_automations(window, is_paused).unwrap();
            rest(&host);
        }
        let resuming =
            (summary_next(&host, &local_id), drawn(&mut rt, "automation/next-run"), side_detail(&host, &local_id));

        assert_eq!(
            (moving, bringing_home, removing, pausing, resuming),
            (
                (None, Some(String::from("待确认")), String::from("待确认")),
                (None, Some(String::from("待确认")), String::from("待确认")),
                (None, Some(String::from("正在停止")), String::from("正在停止")),
                (None, Some(String::from("已暂停")), String::from("已暂停")),
                (None, Some(String::from("待确认")), String::from("待确认")),
            )
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn plan_5_ended_open_move_settles_served_and_unknown_slots_once_and_page_says_so() {
        let world = World::new("plan-5-ended-open-move-slot");
        let served_id = AutomationId::new("auto_served").unwrap();
        let unknown_id = AutomationId::new("auto_unknown").unwrap();
        let host = world.start();
        let (window, mut rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        let anchor = host.core.borrow().kernel.clock.now_utc();
        for (id, name) in [(&served_id, "云端已跑晨报"), (&unknown_id, "结果未知晨报")] {
            host.upsert_automation(AutomationTask {
                id: id.clone(),
                name: String::from(name),
                prompt: String::from("汇总"),
                enabled: true,
                schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
                catch_up: CatchUpPolicy::RunOnceOnWake,
                anchor,
                next_due: None,
            })
            .unwrap();
        }

        // Advance to 08:59:50 (10s before 09:00:00).
        world.clock.advance_millis(69_190_000);
        let slot_0900 = host.core.borrow().kernel.clock.now_utc().epoch_millis() + 10_000;

        // 1. `served_id` moves to cloud: POST creates `sch_made_1` on server, while the HTTP response + all
        // follow-up `schedules()` calls stay unreachable until 09:01 so both open moves span across 09:00.
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(Vec::new()));
        world.cloud.schedule_make_ambiguous.store(true, Ordering::SeqCst);
        let cloud = Arc::clone(&world.cloud);
        *world.cloud.on_schedule_make.lock().unwrap() = Some(Box::new(move || {
            cloud.fail_next_schedules.store(usize::MAX, Ordering::SeqCst);
        }));
        host.automation_action(
            window,
            AutomationAction::Set { id: Some(served_id.clone()), setting: feature_automation::Setting::InCloud(true) },
        )
        .unwrap();
        rest(&host);

        // 2. `unknown_id` moves to cloud: answer is lost (`Unclear`) and server has no schedule/job record for it,
        // so whether 09:00 ran in the cloud is unknown when `look()` later clears the open move.
        host.automation_action(
            window,
            AutomationAction::Set { id: Some(unknown_id.clone()), setting: feature_automation::Setting::InCloud(true) },
        )
        .unwrap();
        rest(&host);
        let loaded_before_nine = codepuppy_automation::AutomationService::load(&world.disk).unwrap();
        assert!(
            loaded_before_nine.is_moving_to_cloud(&served_id) && loaded_before_nine.is_moving_to_cloud(&unknown_id)
        );

        // At 09:00:00 `sch_made_1` fires `job_cloud_9` and completes in the cloud; at 09:01:00 `look()` recovers and reconciles both orphans.
        *world.cloud.fired_override.lock().unwrap() =
            Some(Ok(vec![(String::from("sch_made_1"), String::from("job_cloud_9"), slot_0900)]));
        world.cloud.moves(job("job_cloud_9"), "completed");
        world.clock.advance_millis(70_000);
        world.cloud.fail_next_schedules.store(0, Ordering::SeqCst);
        host.core.borrow().automation.view().look_at_schedules_now();
        host.core.borrow_mut().follow_cloud_schedules();
        rest(&host);

        // Advance past 09:01:05 so local schedule polling ticks: neither 09:00 slot may start locally!
        world.clock.advance_millis(5_000);
        rest(&host);

        host.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(served_id));
        rest(&host);
        let served_page = (drawn(&mut rt, "automation/next-run"), drawn(&mut rt, "automation/run-0-status"));

        host.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(unknown_id));
        rest(&host);
        let unknown_page = (
            drawn(&mut rt, "automation/next-run"),
            drawn(&mut rt, "automation/run-0-status"),
            drawn(&mut rt, "automation/run-0-result"),
        );

        assert_eq!(
            (world.inbox().counts().0, served_page, unknown_page),
            (
                0,
                (Some(String::from("明天 09:00")), Some(String::from("已完成"))),
                (
                    Some(String::from("明天 09:00")),
                    Some(String::from("已跳过")),
                    Some(String::from("云端跳过了这次运行")),
                ),
            )
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn plan_6_resume_all_after_unconfirmed_pause_sends_to_cloud_and_keeps_wish_until_confirmed() {
        let world = World::new("plan-6-resume-after-ambiguous-pause");
        let cloud_id = AutomationId::new("auto_cloud").unwrap();
        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        seed_cloud_task(&host, &cloud_id, "sch_1", "acct_a", true);
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(vec![serde_json::json!({
            "id": "sch_1", "name": "云端项", "cron": "0 9 * * *", "tz": "UTC+08:00",
            "envelope": { "schema_version": 1, "idempotency_key": "cp-cloud", "autonomy": "pipeline",
                          "kind": "research", "input": { "question": "检查" } },
            "enabled": true, "next_fire_at": 1_784_700_000_000_i64, "last_job_id": null,
            "consecutive_failures": 0, "disabled_reason": null, "created_at": 1, "updated_at": 1,
        })]));

        // 1. User presses PauseAll(true): server applies `enabled = false`, while HTTP response + immediate
        // follow-up lookup are lost (`pause_wish == Some(true)`, local `place.enabled` still `true`).
        world.cloud.schedule_change_ambiguous.store(true, Ordering::SeqCst);
        {
            let cloud = Arc::clone(&world.cloud);
            *world.cloud.on_schedule_change.lock().unwrap() = Some(Box::new(move |id, enabled| {
                if let Some(Ok(list)) = cloud.schedules_override.lock().unwrap().as_mut() {
                    for item in list {
                        if item.get("id").and_then(serde_json::Value::as_str) == Some(id) {
                            item["enabled"] = serde_json::json!(enabled);
                        }
                    }
                }
                cloud.fail_next_schedules.store(1, Ordering::SeqCst);
            }));
        }
        let acct = AccountId::new("acct_a").unwrap();
        host.core.borrow_mut().pause_automations(window, true).unwrap();
        rest(&host);
        assert_eq!(
            codepuppy_automation::AutomationService::load(&world.disk).unwrap().pause_wish_of(&acct),
            Some(true)
        );
        let patches_before_resume = world.cloud.schedule_changes.load(Ordering::SeqCst);

        // 2. Before background `look()`, user presses PauseAll(false) ("resume all"); first attempt is lost
        // before reaching server (`enabled` on server remains `false`), so wish MUST be sent AND stay on disk!
        {
            let cloud = Arc::clone(&world.cloud);
            *world.cloud.on_schedule_change.lock().unwrap() = Some(Box::new(move |_, _| {
                cloud.fail_next_schedules.store(1, Ordering::SeqCst);
            }));
        }
        host.core.borrow_mut().pause_automations(window, false).unwrap();
        rest(&host);
        let patches_sent_on_resume = world.cloud.schedule_changes.load(Ordering::SeqCst) - patches_before_resume;
        let wish_on_disk_while_unconfirmed =
            codepuppy_automation::AutomationService::load(&world.disk).unwrap().pause_wish_of(&acct);

        // 3. Network recovers and background `look()` runs: the resume that is still owed switches server back to
        // `enabled = true` and settles cleanly.
        world.cloud.schedule_change_ambiguous.store(false, Ordering::SeqCst);
        {
            let cloud = Arc::clone(&world.cloud);
            *world.cloud.on_schedule_change.lock().unwrap() = Some(Box::new(move |id, enabled| {
                if let Some(Ok(list)) = cloud.schedules_override.lock().unwrap().as_mut() {
                    for item in list {
                        if item.get("id").and_then(serde_json::Value::as_str) == Some(id) {
                            item["enabled"] = serde_json::json!(enabled);
                        }
                    }
                }
            }));
        }
        host.core.borrow().automation.view().look_at_schedules_now();
        host.core.borrow_mut().follow_cloud_schedules();
        rest(&host);
        let reloaded = codepuppy_automation::AutomationService::load(&world.disk).unwrap();
        let enabled_after_look = reloaded.cloud_place(&cloud_id).unwrap().enabled;

        assert_eq!(
            (patches_sent_on_resume, wish_on_disk_while_unconfirmed, enabled_after_look, reloaded.pause_wish_of(&acct),),
            (1, Some(false), true, None)
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn ord_2_paid_answer_and_files_are_fetched_after_retry_disable_pause_or_other_account_move() {
        let world = World::new("ord-2-paid-answer-fetched");
        let other_id = AutomationId::new("auto_other_settled").unwrap();
        let retried_id = AutomationId::new("auto_retried").unwrap();
        let disabled_id = AutomationId::new("auto_disabled").unwrap();
        let paused_id = AutomationId::new("auto_paused").unwrap();
        let switched_id = AutomationId::new("auto_switched").unwrap();
        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        let anchor = host.core.borrow().kernel.clock.now_utc();
        seed_cloud_task(&host, &other_id, "sch_other", "acct_a", true);
        for (id, name) in [
            (&retried_id, "重试迁云"),
            (&disabled_id, "停用迁云"),
            (&paused_id, "暂停迁云"),
            (&switched_id, "换号迁云"),
        ] {
            host.upsert_automation(AutomationTask {
                id: id.clone(),
                name: String::from(name),
                prompt: String::from("汇总"),
                enabled: true,
                schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
                catch_up: CatchUpPolicy::RunOnceOnWake,
                anchor,
                next_due: None,
            })
            .unwrap();
        }

        // Advance to 08:59:50 (10s before 09:00:00).
        world.clock.advance_millis(69_190_000);
        let slot_0900 = host.core.borrow().kernel.clock.now_utc().epoch_millis() + 10_000;
        let slot_0905 = slot_0900 + 300_000;

        // Account `acct_a` also has another task's settled CloudRun at 09:05:00.
        host.core
            .borrow_mut()
            .automation_inline(|h, ids, clock| {
                let owner = codepuppy_automation::CloudOwner {
                    account: AccountId::new("acct_a").unwrap(),
                    name: String::from("a"),
                };
                let settled_run = codepuppy_automation::CloudRun::queued(
                    other_id.clone(),
                    owner,
                    None,
                    job("job_other_905"),
                    UtcTimestamp::from_epoch_millis(slot_0905),
                )
                .with_completed_answer(Some(String::from("other")), None);
                h.in_ledger(ids, clock, |s, c| s.record_cloud_runs(vec![settled_run], c))
            })
            .unwrap();

        // All four press MoveToCloud at 08:59:50: server creates sch_made_1..4, HTTP answers + immediate retries are lost.
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(Vec::new()));
        world.cloud.schedule_make_ambiguous.store(true, Ordering::SeqCst);
        for id in [&retried_id, &disabled_id, &paused_id, &switched_id] {
            host.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(id.clone()));
            world.cloud.fail_next_schedules.store(0, Ordering::SeqCst);
            let cloud = Arc::clone(&world.cloud);
            *world.cloud.on_schedule_make.lock().unwrap() = Some(Box::new(move || {
                cloud.fail_next_schedules.store(usize::MAX, Ordering::SeqCst);
            }));
            host.automation_action(
                window,
                AutomationAction::Set { id: Some(id.clone()), setting: feature_automation::Setting::InCloud(true) },
            )
            .unwrap();
            rest(&host);
        }
        *world.cloud.on_schedule_make.lock().unwrap() = None;

        // Each created schedule fires and completes its paid job at 09:00:00 with a paid answer.
        for (jid, ans) in [
            ("job_retried", "Ans retried"),
            ("job_disabled", "Ans disabled"),
            ("job_paused", "Ans paused"),
            ("job_switched", "Ans switched"),
        ] {
            world.cloud.moves(job(jid), "completed");
            world.cloud.answers.lock().unwrap().insert(job(jid), ans);
        }
        *world.cloud.fired_override.lock().unwrap() = Some(Ok(vec![
            (String::from("sch_made_1"), String::from("job_retried"), slot_0900),
            (String::from("sch_made_2"), String::from("job_disabled"), slot_0900),
            (String::from("sch_made_3"), String::from("job_paused"), slot_0900),
            (String::from("sch_made_4"), String::from("job_switched"), slot_0900),
        ]));

        // Advance to 09:06:00 BEFORE background `look()` succeeds (`fail_next_schedules` still blocks `look()`).
        world.clock.advance_millis(370_000);
        world.cloud.schedule_make_ambiguous.store(false, Ordering::SeqCst);

        // (a) `retried_id` retries MoveToCloud (allow one `schedules()` call for `create_schedule` to adopt `sch_made_1`,
        // while blocking the subsequent background `look()` until all four acts are staged).
        let server_schedules = world.cloud.schedules_override.lock().unwrap().clone();
        *world.cloud.schedules_override.lock().unwrap() = server_schedules.clone();
        world.cloud.fail_next_schedules.store(0, Ordering::SeqCst);
        // Hold `fired_override` temporarily failing so any opportunistic `look()` does not settle yet.
        let saved_fired = world.cloud.fired_override.lock().unwrap().clone();
        *world.cloud.fired_override.lock().unwrap() = Some(Err(false));
        host.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(retried_id.clone()));
        host.automation_action(
            window,
            AutomationAction::SaveAgain { id: retried_id, row: feature_automation::Row::Place },
        )
        .unwrap();
        rest(&host);

        // (b) `disabled_id` is disabled locally (`next_due` becomes `None`).
        host.automation_action(window, AutomationAction::SetEnabled { id: disabled_id, enabled: false }).unwrap();
        rest(&host);

        // (c) `switched_id`: `acct_b` signs in and moves `switched_id` into `acct_b`'s cloud (`sch_made_5`), then `acct_a` returns.
        switch_account_now(&host, Some("acct_b"));
        rest(&host);
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(Vec::new()));
        host.automation_action(
            window,
            AutomationAction::Set { id: Some(switched_id), setting: feature_automation::Setting::InCloud(true) },
        )
        .unwrap();
        rest(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        *world.cloud.schedules_override.lock().unwrap() = server_schedules;

        // (d) `paused_id`: all automations are paused (`next_due` becomes `None`).
        host.core.borrow_mut().pause_automations(window, true).unwrap();
        rest(&host);

        // Now network recovers for `look()` under `acct_a`: all four paid answers from 09:00 MUST be fetched!
        *world.cloud.fired_override.lock().unwrap() = saved_fired;
        host.core.borrow().automation.view().look_at_schedules_now();
        host.core.borrow_mut().follow_cloud_schedules();
        rest(&host);

        let loaded = codepuppy_automation::AutomationService::load(&world.disk).unwrap();
        let has_answer = |jid: &str, expected: &str| {
            loaded.cloud_run(&job(jid)).and_then(|r| r.answer.as_ref()).is_some_and(|a| a.summary == expected)
        };
        assert_eq!(
            (
                has_answer("job_retried", "Ans retried"),
                has_answer("job_disabled", "Ans disabled"),
                has_answer("job_paused", "Ans paused"),
                has_answer("job_switched", "Ans switched"),
            ),
            (true, true, true, true)
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn ord_4_clock_behind_or_set_back_never_starts_cloud_served_slot_twice() {
        let world = World::new("ord-4-clock-lag-and-setback");
        let lag_id = AutomationId::new("auto_lag").unwrap();
        let setback_id = AutomationId::new("auto_setback").unwrap();
        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        let anchor = host.core.borrow().kernel.clock.now_utc();
        for (id, name) in [(&lag_id, "本机慢钟"), (&setback_id, "回拨时钟")] {
            host.upsert_automation(AutomationTask {
                id: id.clone(),
                name: String::from(name),
                prompt: String::from("汇总"),
                enabled: true,
                schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
                catch_up: CatchUpPolicy::RunOnceOnWake,
                anchor,
                next_due: None,
            })
            .unwrap();
        }

        // Advance to local 08:59:50 (10s before 09:00:00).
        world.clock.advance_millis(69_190_000);
        let slot_0900 = host.core.borrow().kernel.clock.now_utc().epoch_millis() + 10_000;

        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(Vec::new()));
        world.cloud.schedule_make_ambiguous.store(true, Ordering::SeqCst);
        for id in [&lag_id, &setback_id] {
            world.cloud.fail_next_schedules.store(0, Ordering::SeqCst);
            let cloud = Arc::clone(&world.cloud);
            *world.cloud.on_schedule_make.lock().unwrap() = Some(Box::new(move || {
                cloud.fail_next_schedules.store(usize::MAX, Ordering::SeqCst);
            }));
            host.automation_action(
                window,
                AutomationAction::Set { id: Some(id.clone()), setting: feature_automation::Setting::InCloud(true) },
            )
            .unwrap();
            rest(&host);
        }
        *world.cloud.on_schedule_make.lock().unwrap() = None;

        // Cloud clock hits 09:00:00 and both orphan schedules fire & complete paid jobs at `slot_0900`,
        // while local clock is STILL at 08:59:55 (5s behind cloud!) when `look()` reconciles `lag_id` & `setback_id`!
        world.clock.advance_millis(5_000);
        world.cloud.moves(job("job_lag_9"), "completed");
        world.cloud.moves(job("job_sb_9"), "completed");
        *world.cloud.fired_override.lock().unwrap() = Some(Ok(vec![
            (String::from("sch_made_1"), String::from("job_lag_9"), slot_0900),
            (String::from("sch_made_2"), String::from("job_sb_9"), slot_0900),
        ]));
        world.cloud.fail_next_schedules.store(0, Ordering::SeqCst);
        host.core.borrow().automation.view().look_at_schedules_now();
        host.core.borrow_mut().follow_cloud_schedules();
        rest(&host);

        // 1. Local clock catches up across 09:00:00 -> 09:01:00: `lag_id` must NOT run 09:00 locally!
        world.clock.advance_millis(65_000);
        rest(&host);
        let lag_local_runs = runs(&host).into_iter().filter(|r| r.automation == lag_id).count();

        // 2. Now set local wall clock BACK 10 minutes to 08:51:00 (> 5 min setback) and advance across 09:00:00 again:
        // `setback_id` (and `lag_id`) already ran `slot_0900` in the cloud, so neither may start 09:00 locally!
        world.clock.adjust_wall_millis(-600_000);
        world.clock.advance_millis(1_000);
        rest(&host);
        world.clock.advance_millis(600_000);
        rest(&host);
        let setback_local_runs = runs(&host).into_iter().filter(|r| r.automation == setback_id).count();

        assert_eq!((lag_local_runs, setback_local_runs), (0, 0));
        host.shutdown(PATIENCE);
    }

    #[test]
    fn ord_5_refused_second_move_attempt_never_clears_first_open_attempt() {
        let world = World::new("ord-5-refused-retry-keeps-first");
        let daily_id = AutomationId::new("auto_daily_p5").unwrap();
        let host = world.start();
        let (window, _rt) = open(&host);
        switch_account_now(&host, Some("acct_a"));
        rest(&host);
        let anchor = host.core.borrow().kernel.clock.now_utc();
        host.upsert_automation(AutomationTask {
            id: daily_id.clone(),
            name: String::from("重试不抹前账"),
            prompt: String::from("汇总"),
            enabled: true,
            schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
            catch_up: CatchUpPolicy::RunOnceOnWake,
            anchor,
            next_due: None,
        })
        .unwrap();

        // Advance to 08:59:50 (10s before 09:00:00).
        world.clock.advance_millis(69_190_000);
        let slot_0900 = host.core.borrow().kernel.clock.now_utc().epoch_millis() + 10_000;

        // 1. Press #1 on MoveToCloud: answer is lost (`Unclear`) while Press #1's POST is still committing `sch_1`
        // on the server (so `schedules_override` is still `[]` when Press #2 runs its pre-check!).
        let delayed_sch: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
        let delayed_out = Arc::clone(&delayed_sch);
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(Vec::new()));
        world.cloud.schedule_make_ambiguous.store(true, Ordering::SeqCst);
        {
            let cloud = Arc::clone(&world.cloud);
            *world.cloud.on_schedule_make.lock().unwrap() = Some(Box::new(move || {
                cloud.fail_next_schedules.store(usize::MAX, Ordering::SeqCst);
            }));
        }
        host.automation_action(
            window,
            AutomationAction::Set { id: Some(daily_id.clone()), setting: feature_automation::Setting::InCloud(true) },
        )
        .unwrap();
        rest(&host);
        *world.cloud.on_schedule_make.lock().unwrap() = None;
        if let Some(Ok(mut list)) = world.cloud.schedules_override.lock().unwrap().take() {
            *delayed_out.lock().unwrap() = std::mem::take(&mut list);
        }
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(Vec::new()));

        // 2. Press #2 on MoveToCloud (retry): `GET /schedules` sees `[]` (Press #1 not visible yet), and Press #2's
        // `POST` receives a definite 4xx refusal (`CertainlyNotMade`). Press #1 MUST remain open on disk!
        world.cloud.schedule_make_ambiguous.store(false, Ordering::SeqCst);
        *world.cloud.schedule_make_refusal.lock().unwrap() =
            Some(CloudFailure::InvalidRequest { code: Some(String::from("schedule_limit_reached")) });
        world.cloud.fail_next_schedules.store(0, Ordering::SeqCst);
        *world.cloud.fired_override.lock().unwrap() = Some(Err(false));
        host.automation_action(
            window,
            AutomationAction::SaveAgain { id: daily_id.clone(), row: feature_automation::Row::Place },
        )
        .unwrap();
        rest(&host);
        let still_holding_after_press2 =
            codepuppy_automation::AutomationService::load(&world.disk).unwrap().is_moving_to_cloud(&daily_id);

        // Press #1's `sch_made_1` now commits on the server and fires `job_p1` at 09:00:00 while local clock crosses 09:00:05.
        *world.cloud.schedules_override.lock().unwrap() = Some(Ok(delayed_sch.lock().unwrap().clone()));
        world.clock.advance_millis(15_000);
        rest(&host);
        let local_starts_at_0900 = world.inbox().counts().0;

        // At 09:01:00 `look()` succeeds: fetches `job_p1` and deletes orphan `sch_made_1`!
        world.cloud.moves(job("job_p1"), "completed");
        world.cloud.answers.lock().unwrap().insert(job("job_p1"), "Paid Press 1");
        *world.cloud.fired_override.lock().unwrap() =
            Some(Ok(vec![(String::from("sch_made_1"), String::from("job_p1"), slot_0900)]));
        world.clock.advance_millis(55_000);
        host.core.borrow().automation.view().look_at_schedules_now();
        host.core.borrow_mut().follow_cloud_schedules();
        rest(&host);

        let loaded = codepuppy_automation::AutomationService::load(&world.disk).unwrap();
        assert_eq!(
            (
                local_starts_at_0900,
                still_holding_after_press2,
                world.cloud.schedule_deletes.load(Ordering::SeqCst),
                loaded.cloud_run(&job("job_p1")).is_some(),
            ),
            (0, true, 1, true)
        );
        host.shutdown(PATIENCE);
    }

    #[test]
    fn pressing_a_drawn_plan_or_limit_choice_after_options_shift_saves_the_drawn_value() {
        let world = World::new("drawn-plan-limit-shift");
        let host = world.start();
        let id = AutomationId::new("auto_shift").unwrap();
        host.upsert_automation(AutomationTask {
            id: id.clone(),
            name: String::from("shift"),
            prompt: String::from("check"),
            enabled: true,
            schedule: ScheduleSpec::cron("15 8 * * *").unwrap(),
            catch_up: CatchUpPolicy::SkipMissed,
            anchor: world.clock.now_utc(),
            next_due: None,
        })
        .unwrap();
        host.core
            .borrow_mut()
            .automation_inline(|h, ids, clock| {
                h.update(&id, TaskEdit { max_minutes: Some(20), ..TaskEdit::default() }, ids, clock)
            })
            .unwrap();

        let (w1, mut rt1) = open(&host);
        let (w2, mut rt2) = open(&host);
        press(&mut rt1, "automation/tab#2");
        press(&mut rt2, "automation/tab#2");

        // Window 2 drew limits `[5, 10, 15, 20, 30, 45, ...]` (index 4 = 30 min) and clocks with `08:15`
        // at index 17 (so index 19 = 09:00). Window 1 now saves standard 15 min and 08:00, removing 20 and 08:15.
        select(&mut rt1, "automation/limit", 2);
        select(&mut rt1, "automation/clock", 16);
        rest(&host);
        let _ = w1;

        // Before Window 2 redraws, user chooses drawn index 4 (30 min) and drawn index 19 (09:00) in Window 2.
        host.automation_intent(w2, UiIntent::Choose { listbox: "automation/limit", index: 4 }).unwrap();
        host.automation_intent(w2, UiIntent::Choose { listbox: "automation/clock", index: 19 }).unwrap();
        rest(&host);

        let loaded = codepuppy_automation::AutomationService::load(&world.disk).unwrap();
        let saved_limit = loaded.options(&id).max_minutes;
        let saved_schedule = loaded.task(&id).unwrap().schedule.clone();
        assert_eq!((saved_limit, saved_schedule), (30, ScheduleSpec::cron("0 9 * * *").unwrap()));
        host.shutdown(PATIENCE);
    }

    #[test]
    fn run_selected_automation_command_binds_to_drawn_task_and_never_falls_back_to_another() {
        let world = World::new("run-selected-drawn-id");
        let host = world.start();
        let id_a = AutomationId::new("auto_a").unwrap();
        let id_b = AutomationId::new("auto_b").unwrap();
        for (id, name) in [(&id_a, "first"), (&id_b, "second")] {
            host.upsert_automation(AutomationTask {
                id: id.clone(),
                name: String::from(name),
                prompt: String::from(name),
                enabled: true,
                schedule: ScheduleSpec::Interval { every_minutes: 60 },
                catch_up: CatchUpPolicy::SkipMissed,
                anchor: world.clock.now_utc(),
                next_due: None,
            })
            .unwrap();
        }

        let (w1, mut rt1) = open(&host);
        let (w2, _rt2) = open(&host);
        host.core.borrow_mut().own::<AutomationScope>().select_automation(w1, Some(id_a.clone()));
        redraw(&mut rt1);

        // Window 2 deletes `auto_a`. The shortcut was pressed in window 1 before it drew that, and is handed on before
        // or after the frame that does.
        host.automation_action(w2, AutomationAction::Delete(id_a)).unwrap();
        rest(&host);
        for is_drawn in [false, true] {
            if is_drawn {
                rt1.invalidate();
                rt1.frame(1.0 / 60.0);
            }
            host.run_command(w1, Command::AutomationRunNow).unwrap();
            rest(&host);
            let gone = AutomationError::Domain(codepuppy_automation::DomainError::UnknownAutomation);
            assert_eq!((host.job_error(w1), runs(&host).len()), (Some(gone.into()), 0), "drawn: {is_drawn}");
        }
        host.shutdown(PATIENCE);
    }

    /// Somebody else's sign-in came through after it was looked at what a press was made on, and before anything was done
    /// about it. It is still what the one before wanted, and nothing of the other one's changes or is paid by them.
    #[test]
    fn a_press_is_of_the_account_it_was_made_under() {
        let (here, there) = (hourly(), AutomationId::new("auto_of_b").unwrap());
        let moves = feature_automation::Setting::InCloud(true);
        let presses = [
            None,
            Some(AutomationAction::SetEnabled { id: there.clone(), enabled: false }),
            Some(AutomationAction::Delete(there.clone())),
            Some(AutomationAction::Set { id: Some(here.clone()), setting: moves }),
            Some(AutomationAction::RunNow(here)),
        ];
        let mut wrong = Vec::new();
        for (at, press) in presses.into_iter().enumerate() {
            let (world, name) = (World::new(&format!("press-between-{at}")), format!("{press:?}"));
            let host = world.start();
            *world.cloud.schedules_override.lock().unwrap() = Some(Err(false));
            let (window, mut rt) = open(&host);
            switch_account_now(&host, Some("acct_a"));
            host.upsert_automation(world.hourly()).unwrap();
            seed_cloud_task(&host, &there, "sch_b", "acct_b", true);
            rest(&host);
            redraw(&mut rt);

            let pauses = crate::bindings::sidebar::SidebarTarget::PauseAutomations(true);
            assert!(host.accepts(window, press.as_ref().map_or(pauses.depends_on(), AutomationAction::depends_on)));
            switch_account_unseen(&host, Some("acct_b"));
            match press {
                Some(press) => host.automation_action(window, press).unwrap(),
                None => host.core.borrow_mut().pause_automations(window, true).unwrap(),
            }
            rest(&host);
            let runs: Vec<_> = runs(&host).into_iter().map(|run| (run.account.unwrap(), run.phase)).collect();
            let core = host.core.borrow();
            let service = core.automation.view.service().unwrap();
            let of_b = service.cloud_place(&there).map(|place| (place.enabled, place.wish.clone()));
            let of_a = (AccountId::new("acct_a").unwrap(), RunPhase::Queued);
            let became = (of_b, service.paused(), service.pending_cloud_schedules().len(), runs);
            if became != (Some((true, None)), false, 0, if at == 4 { vec![of_a] } else { Vec::new() }) {
                wrong.push((name, became));
            }
            drop(core);
            host.shutdown(PATIENCE);
        }
        assert_eq!(wrong, []);
    }

    /// Whoever pressed pays for the question. With somebody else in by then nobody is asked, and the sentence is still
    /// in the field for whoever is there.
    #[test]
    fn a_question_to_a_model_is_of_the_account_it_was_pressed_under() {
        let mut wrong = Vec::new();
        for (at, (by, then)) in
            [(Some("acct_a"), Some("acct_b")), (Some("acct_a"), None), (None, Some("acct_b"))].into_iter().enumerate()
        {
            let world = World::new(&format!("model-between-{at}"));
            let host = world.start();
            let (window, mut rt) = unclear(&host);
            switch_account_now(&host, by);
            rest(&host);
            redraw(&mut rt);

            assert!(host.accepts(window, AutomationAction::AskModel.depends_on()));
            switch_account_unseen(&host, then);
            host.automation_action(window, AutomationAction::AskModel).unwrap();
            rest(&host);
            let new = host.core.borrow().windows.get(&window).unwrap().parts.automation().new.clone().unwrap();
            let paid = (asked(&world).len(), world.engines.inbox.removed.lock().unwrap().len());
            let can_ask = has(&mut rt, ASK) && reads(&mut rt, &said(Message::AutomationModelUnavailable));
            if (paid, new.sentence.as_str(), can_ask) != ((0, 0), UNCLEAR, true) {
                wrong.push((by, then, paid, new.sentence.clone(), can_ask));
            }
            press(&mut rt, ASK);
            rest(&host);
            if asked(&world).len() != 1 {
                wrong.push((by, then, (asked(&world).len(), 0), String::from("pressed by who is there"), can_ask));
            }
            host.shutdown(PATIENCE);
        }
        assert_eq!(wrong, []);
    }
}
