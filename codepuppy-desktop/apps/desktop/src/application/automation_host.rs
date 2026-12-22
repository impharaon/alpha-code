//! The automation host: the automation domain over this data root's tasks-and-runs ledger and the
//! engine side of a run. The automations page binding only projects the copy it hands out.
//!
//! A run is recorded before it is staged; the stage is a `queue` prompt that is only steered once
//! the ledger says it is staged, so a lost receipt is reconciled on the next start by a read-only
//! probe and the slot fires exactly once. A run's report opens read-only in the preview pane.
//!
//! [`ScheduleWatch`] is what the schedule's poll remembers. The poll reads the published copy of the
//! state and never the host itself, which a worker may be holding while it talks to the engine.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_automation::{
    AutomationContext, AutomationEnginePort, AutomationService, AutomationStoragePort, AutomationTask, BeginOutcome,
    DomainError, DueWork, EngineRefusal, LinkedCloudJob, RecoveredRun, RunPhase, RunRecord, ScheduleSpec, Snapshot,
    StageRequest, StagedProbe, TurnOutcome,
};
use codepuppy_contracts::entities::{
    AutomationId, AutomationRunId, CloudJobId, PreviewResourceRef, SessionId, StagedPromptRef, WindowId,
};
use codepuppy_contracts::ports::{ClockPort, IdMintPort, MonotonicInstant};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use codepuppy_platform::WakeDetector;

use crate::composition::engine::LazyEngine;

/// How often a run that has not ended is looked up.
pub(crate) const FOLLOW_EVERY: Duration = Duration::from_secs(5);
/// How long the schedule leaves the engine alone after it could not work with it. Shorter than what
/// still counts as on time, so a slot survives an engine that starts at the second attempt.
pub(crate) const RETRY_AFTER: Duration = Duration::from_secs(30);
/// How often the cloud is asked about the jobs a run waits for.
pub(crate) const CLOUD_EVERY: Duration = Duration::from_secs(15);

/// The schedules a new automation can be made with: every hour, every day and every week from the
/// moment it is made. They need no time zone, which the host does not know.
pub(crate) const NEW_SCHEDULES: [ScheduleSpec; 3] = [
    ScheduleSpec::Interval { every_minutes: 60 },
    ScheduleSpec::Interval { every_minutes: 24 * 60 },
    ScheduleSpec::Interval { every_minutes: 7 * 24 * 60 },
];

/// The automation a window is about to make.
pub struct NewAutomation {
    /// What it is told to do: what was typed for it, or the message of the window's chat while
    /// nothing was.
    pub(crate) typed: String,
    pub(crate) message: String,
    /// Index of its schedule in [`NEW_SCHEDULES`].
    pub(crate) schedule: usize,
}

/// Why an automation action did not take effect.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AutomationError {
    #[error("no engine is connected, so nothing can run")]
    EngineOffline,
    #[error("the automation ledger is unreadable; it was left untouched")]
    LedgerUnreadable(DomainError),
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// Stands in for the engine while none is connected: nothing reaches it, and a probe says so.
struct NoEngine;

impl AutomationEnginePort for NoEngine {
    fn stage(&self, _: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport })
    }

    fn steer(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport })
    }

    fn cancel(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport })
    }

    fn probe(&self, _: &StagedPromptRef) -> StagedProbe {
        StagedProbe::Unreachable { cause: AmbiguousCause::Transport }
    }
}

/// What the schedule's poll remembers from one call to the next. Every copy of the state shares it.
#[derive(Debug, Default)]
struct ScheduleWatch(Mutex<Watched>);

#[derive(Debug, Default)]
struct Watched {
    wake: WakeDetector,
    /// Work of the schedule is on its way; more is only handed over once it has ended.
    under_way: bool,
    /// When unfinished runs were last looked up.
    followed: Option<MonotonicInstant>,
    /// When the schedule last failed.
    failed: Option<MonotonicInstant>,
    /// The cloud is being asked about the jobs runs wait for.
    asking: bool,
    /// When it was last asked.
    asked: Option<MonotonicInstant>,
}

impl ScheduleWatch {
    fn watched(&self) -> MutexGuard<'_, Watched> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a turn of the schedule needs the engine for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScheduleNeed {
    /// Nothing: slots have passed that start no run.
    Ledger,
    /// Unfinished runs are looked up.
    LookUp,
    /// A run starts.
    Start,
}

/// One turn of the schedule on its way. The next one waits until this is dropped, which also happens
/// when a lane refuses its work or a worker ends early.
#[derive(Debug)]
pub(crate) struct ScheduleTurn(Arc<ScheduleWatch>);

impl ScheduleTurn {
    /// The turn failed: a due slot stays due and is tried again after [`RETRY_AFTER`].
    pub(crate) fn failed(&self, at: MonotonicInstant) {
        self.0.watched().failed = Some(at);
    }
}

impl Drop for ScheduleTurn {
    fn drop(&mut self) {
        self.0.watched().under_way = false;
    }
}

/// One question to the cloud about the jobs runs wait for, on its way. The next one waits until this
/// is dropped.
pub(crate) struct CloudTurn(Arc<ScheduleWatch>);

impl Drop for CloudTurn {
    fn drop(&mut self) {
        self.0.watched().asking = false;
    }
}

/// Whether `pause` is over since then.
fn rested(now: MonotonicInstant, since: Option<MonotonicInstant>, pause: Duration) -> bool {
    since.is_none_or(|since| u128::from(now.saturating_elapsed_since(since)) >= pause.as_nanos())
}

/// The automation domain of one data root.
pub struct AutomationHost {
    service: Result<AutomationService, DomainError>,
    storage: Box<dyn AutomationStoragePort>,
    /// The engine of scheduled runs and recovery.
    engine: Option<Arc<dyn AutomationEnginePort>>,
    /// The engine behind it when it starts on demand.
    on_demand: Option<Arc<LazyEngine>>,
    recovered: Vec<RecoveredRun>,
    watch: Arc<ScheduleWatch>,
    chosen: ChosenSchedules,
}

/// The schedule each window chose for the automation it is about to make, as an index into
/// [`NEW_SCHEDULES`]. Every copy of the state shares it.
type ChosenSchedules = Arc<Mutex<BTreeMap<WindowId, usize>>>;

/// A copy of the automation state for reading: pages and snapshots read it while a change may be
/// running on the host's background worker, so drawing never waits for the ledger.
#[derive(Clone, Debug)]
pub struct AutomationView {
    service: Result<AutomationService, DomainError>,
    recovered: Vec<RecoveredRun>,
    watch: Arc<ScheduleWatch>,
    chosen: ChosenSchedules,
}

impl AutomationHost {
    /// Reads the ledger and, with an engine connected, reconciles every unfinished run read-only.
    /// An unreadable ledger is reported and never replaced.
    pub fn open(
        storage: Box<dyn AutomationStoragePort>,
        engine: Option<Arc<dyn AutomationEnginePort>>,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Self {
        let mut host = Self::unread(storage, engine, None);
        host.restore(ids, clock);
        host
    }

    /// A host that has not read its ledger yet; [`Self::restore`] does, before anything else runs on
    /// it. `on_demand` is the engine behind `engine` when it starts on first use.
    pub(crate) fn unread(
        storage: Box<dyn AutomationStoragePort>,
        engine: Option<Arc<dyn AutomationEnginePort>>,
        on_demand: Option<Arc<LazyEngine>>,
    ) -> Self {
        Self {
            service: Ok(AutomationService::default()),
            storage,
            engine,
            on_demand,
            recovered: Vec::new(),
            watch: Arc::default(),
            chosen: Arc::default(),
        }
    }

    /// Reads the ledger and reconciles every unfinished run read-only. With an engine that starts on
    /// demand, only an unfinished run starts it.
    pub(crate) fn restore(&mut self, ids: &dyn IdMintPort, clock: &dyn ClockPort) {
        self.service = AutomationService::load(self.storage.as_ref());
        if let (Ok(service), Some(engine)) = (self.service.as_mut(), self.engine.as_ref()) {
            let ctx = AutomationContext { engine: engine.as_ref(), storage: self.storage.as_ref(), ids, clock };
            self.recovered = service.recover_on_startup(&ctx);
        }
    }

    /// Whether an automation is switched on, so the schedule has something to run.
    pub(crate) fn has_enabled_schedule(&self) -> bool {
        self.service.as_ref().is_ok_and(|service| service.snapshot().tasks.iter().any(|task| task.enabled))
    }

    /// Reads the ledger again after the data root was emptied: whatever it holds now is the state,
    /// and nothing is written.
    pub fn reload(&mut self) {
        self.service = AutomationService::load(self.storage.as_ref());
        self.recovered.clear();
    }

    /// A copy of the current state for readers.
    pub fn view(&self) -> AutomationView {
        AutomationView {
            service: self.service.clone(),
            recovered: self.recovered.clone(),
            watch: Arc::clone(&self.watch),
            chosen: Arc::clone(&self.chosen),
        }
    }

    /// Unfinished runs the start reconciled, with what each became.
    pub fn recovered(&self) -> &[RecoveredRun] {
        &self.recovered
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        self.service.as_ref().ok().map(AutomationService::snapshot)
    }

    pub fn run(&self, run: &AutomationRunId) -> Option<RunRecord> {
        self.service.as_ref().ok().and_then(|service| service.run(run).cloned())
    }

    fn with<T>(
        &mut self,
        needs_engine: bool,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
        act: impl FnOnce(&mut AutomationService, &AutomationContext<'_>) -> Result<T, DomainError>,
    ) -> Result<T, AutomationError> {
        let service = self.service.as_mut().map_err(|error| AutomationError::LedgerUnreadable(error.clone()))?;
        let engine: &dyn AutomationEnginePort = match &self.engine {
            Some(engine) => engine.as_ref(),
            None if needs_engine => return Err(AutomationError::EngineOffline),
            None => &NoEngine,
        };
        let ctx = AutomationContext { engine, storage: self.storage.as_ref(), ids, clock };
        Ok(act(service, &ctx)?)
    }

    pub fn upsert(
        &mut self,
        task: AutomationTask,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.upsert_task(task, ctx))
    }

    pub fn set_enabled(
        &mut self,
        id: &AutomationId,
        enabled: bool,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.set_enabled(id, enabled, ctx).map(|_| ()))
    }

    /// Starts a run by hand. An engine that starts on demand is held by the caller already: one that
    /// does not start is found out before anything is recorded, so nothing is left to reconcile.
    pub fn run_now(
        &mut self,
        id: &AutomationId,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<BeginOutcome, AutomationError> {
        let Some(on_demand) = self.on_demand.clone() else {
            return self.with(true, ids, clock, |service, ctx| service.run_now(id, ctx));
        };
        let by_hand = on_demand.automation(ActivationPolicy::OnDemand, ActivationReason::UserAction);
        let begun = self.with(true, ids, clock, |service, ctx| {
            service.run_now(id, &AutomationContext { engine: &by_hand, ..*ctx })
        });
        self.release_ended();
        begun
    }

    /// One turn of the schedule: looks up every unfinished run, so one that has ended no longer
    /// stands in the way, then starts every due slot. A cloud job in `abandoned` is not waited for.
    pub(crate) fn run_schedule(
        &mut self,
        abandoned: &BTreeSet<CloudJobId>,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(true, ids, clock, |service, ctx| Ok(service.follow(abandoned, ctx)))?;
        self.watch.watched().followed = Some(clock.monotonic());
        self.tick(ids, clock).map(|_| ())
    }

    /// Records what the cloud reported about a job the run of `session` started.
    pub(crate) fn record_cloud_job(
        &mut self,
        session: &SessionId,
        report: LinkedCloudJob,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.record_cloud_job(session, report, ctx).map(|_| ()))
    }

    /// Records how far a cloud job is, for every run that started it. A job no run started changes
    /// nothing.
    pub(crate) fn record_cloud_progress(
        &mut self,
        report: &LinkedCloudJob,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| {
            for run in service.snapshot().runs {
                let Some(linked) = run.cloud_jobs.iter().find(|linked| linked.job == report.job) else { continue };
                // A report that does not count the steps leaves those counted before.
                let report = LinkedCloudJob { steps: report.steps.or(linked.steps), ..report.clone() };
                service.record_cloud_job(&run.staged.session_id, report, ctx)?;
            }
            Ok(())
        })
    }

    /// The engine a run held may be reclaimed once the run is over, however it ended.
    fn release_ended(&self) {
        let (Some(on_demand), Ok(service)) = (&self.on_demand, &self.service) else { return };
        let held = on_demand.running_turns();
        if held.is_empty() {
            return;
        }
        let ended = service.snapshot().runs.into_iter().filter(|run| run.phase.is_terminal());
        for run in ended.filter(|run| held.contains(&run.staged.session_id)) {
            on_demand.work_settled(&run.staged.session_id);
        }
    }

    /// Starts every due slot.
    pub fn tick(&mut self, ids: &dyn IdMintPort, clock: &dyn ClockPort) -> Result<usize, AutomationError> {
        let started = self.with(true, ids, clock, |service, ctx| service.tick(ctx).map(|report| report.started.len()));
        self.release_ended();
        started
    }

    pub fn advance(
        &mut self,
        run: &AutomationRunId,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<RunPhase, AutomationError> {
        self.with(true, ids, clock, |service, ctx| service.advance(run, ctx))
    }

    pub fn settle(
        &mut self,
        run: &AutomationRunId,
        outcome: TurnOutcome,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<RunPhase, AutomationError> {
        let phase = self.with(false, ids, clock, |service, ctx| service.settle(run, outcome, ctx));
        self.release_ended();
        phase
    }

    pub fn cancel(
        &mut self,
        run: &AutomationRunId,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<RunPhase, AutomationError> {
        let phase = self.with(true, ids, clock, |service, ctx| service.cancel(run, ctx));
        self.release_ended();
        phase
    }

    /// The report of a finished run, to open read-only; reopening never runs anything again.
    pub fn open_report(&self, run: &AutomationRunId) -> Result<PreviewResourceRef, AutomationError> {
        self.view().open_report(run)
    }
}

impl AutomationView {
    /// Unfinished runs the start reconciled, with what each became.
    pub fn recovered(&self) -> &[RecoveredRun] {
        &self.recovered
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        self.service.as_ref().ok().map(AutomationService::snapshot)
    }

    /// The report of a finished run, to open read-only; reopening never runs anything again.
    pub fn open_report(&self, run: &AutomationRunId) -> Result<PreviewResourceRef, AutomationError> {
        let service = self.service.as_ref().map_err(|error| AutomationError::LedgerUnreadable(error.clone()))?;
        Ok(service.open_report(run)?.clone())
    }

    /// The ledger the view copied, or `None` while it is unreadable.
    pub fn service(&self) -> Option<&AutomationService> {
        self.service.as_ref().ok()
    }

    /// The schedule `window` chose for the automation it is about to make; the first one until it did.
    pub(crate) fn chosen_schedule(&self, window: WindowId) -> usize {
        self.chosen.lock().unwrap_or_else(PoisonError::into_inner).get(&window).copied().unwrap_or_default()
    }

    /// `window` chose the schedule at `index` of [`NEW_SCHEDULES`].
    pub(crate) fn choose_schedule(&self, window: WindowId, index: usize) {
        self.chosen.lock().unwrap_or_else(PoisonError::into_inner).insert(window, index);
    }

    /// Why nothing can run while the ledger is unreadable.
    pub(crate) fn readable(&self) -> Result<(), AutomationError> {
        self.service.as_ref().map(|_| ()).map_err(|error| AutomationError::LedgerUnreadable(error.clone()))
    }

    /// The next turn of the schedule, when there is something to do now and no turn is under way.
    /// Reads the clock and this copy only. After a sleep, a jump of the wall clock or when `woke`,
    /// runs are looked up and a failed start is tried again at once.
    pub(crate) fn take_turn(&self, clock: &dyn ClockPort, woke: bool) -> Option<(ScheduleTurn, ScheduleNeed)> {
        let service = self.service.as_ref().ok()?;
        let now = clock.monotonic();
        let mut watched = self.watch.watched();
        if watched.wake.observe(clock).is_some() || woke {
            watched.followed = None;
            watched.failed = None;
        }
        if watched.under_way || !rested(now, watched.failed, RETRY_AFTER) {
            return None;
        }
        let due = service.due_at(clock.now_utc());
        // A slot that finds a run active needs to know whether that run has ended meanwhile.
        let look_up =
            service.has_unfinished() && (due != DueWork::Nothing || rested(now, watched.followed, FOLLOW_EVERY));
        let need = match due {
            DueWork::Start => ScheduleNeed::Start,
            _ if look_up => ScheduleNeed::LookUp,
            DueWork::Passed => ScheduleNeed::Ledger,
            DueWork::Nothing => return None,
        };
        watched.under_way = true;
        Some((ScheduleTurn(Arc::clone(&self.watch)), need))
    }

    /// The cloud jobs unfinished runs wait for.
    pub(crate) fn awaited_cloud_jobs(&self) -> Vec<CloudJobId> {
        self.service.as_ref().map_or_else(|_| Vec::new(), |service| service.awaited_cloud_jobs().cloned().collect())
    }

    /// The next question to the cloud about them, unless one is on its way or was asked a moment ago.
    pub(crate) fn take_cloud_turn(&self, clock: &dyn ClockPort) -> Option<CloudTurn> {
        let now = clock.monotonic();
        let mut watched = self.watch.watched();
        if watched.asking || !rested(now, watched.asked, CLOUD_EVERY) {
            return None;
        }
        (watched.asking, watched.asked) = (true, Some(now));
        Some(CloudTurn(Arc::clone(&self.watch)))
    }
}
