//! The automation host: the automation domain over this data root's tasks-and-runs ledger and the
//! engine side of a run. The automations page binding only projects the copy it hands out.
//!
//! A run is recorded before it is staged; the stage is a `queue` prompt that is only steered once
//! the ledger says it is staged, so a lost receipt is reconciled on the next start by a read-only
//! probe and the slot fires exactly once. A run's report opens read-only in the preview pane.
//!
//! Nobody attends a run, and the desktop's extension in the engine has to know that before the turn
//! starts: otherwise what the run asks for waits for a person until it runs out. That engine is the one
//! the conversations use, so the windows must not take a run for a chat either. [`UnattendedList`]
//! hands every engine the whole list and waits until it works by it, with the project of each run open in
//! that engine's fence. What a run needs of an engine is then asked under the very lease that engine
//! confirmed the list under, so it never reaches another.
//!
//! [`ScheduleWatch`] is what the schedule's poll remembers. The poll reads the published copy of the
//! state and never the host itself, which a worker may be holding while it talks to the engine.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_automation::{
    AUTOMATIC_AGENT, AutomationContext, AutomationEnginePort, AutomationService, AutomationStoragePort, AutomationTask,
    BeginOutcome, DomainError, DueWork, EndedRun, EngineRefusal, LinkedCloudJob, LocalZone, RecoveredRun, RunPhase,
    RunRecord, ScheduleSpec, Snapshot, StageRequest, StagedProbe, TaskEdit, TaskOptions, TurnOutcome, UnattendedRun,
    UnattendedRunsPort,
};
use codepuppy_contracts::entities::{
    AutomationId, AutomationRunId, CanonicalDirectory, CloudJobId, PreviewResourceRef, SessionId, StagedPromptRef,
    WindowId,
};
use codepuppy_contracts::ports::{ClockPort, IdMintPort, MonotonicInstant};
use codepuppy_contracts::primitives::{AmbiguousCause, LeaseGeneration, LeaseOwner, MutationFailure};
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason, RuntimeState};
use codepuppy_contracts::system::SystemFailure;
use codepuppy_engine::UnattendedDelivery;
use codepuppy_engine::sidecar_wire::UnattendedSession;
use codepuppy_platform::{RootOwnership, WakeDetector};
use feature_automation::TaskField;

use super::automation_wakes::WakePlan;
use crate::composition::engine::{DirectoryOpened, EngineDemand, EngineRuntimePorts, HeldEngine, LazyEngine};
use crate::composition::local::FENCE_REVISION;
use crate::runtime::{IdleBlocker, ResourceKey};

/// How often a run that has not ended is looked up.
pub(crate) const FOLLOW_EVERY: Duration = Duration::from_secs(5);
/// How long the schedule leaves the engine alone after it could not work with it. Shorter than what
/// still counts as on time, so a slot survives an engine that starts at the second attempt.
pub(crate) const RETRY_AFTER: Duration = Duration::from_secs(30);
/// How often the cloud is asked about the jobs a run waits for.
pub(crate) const CLOUD_EVERY: Duration = Duration::from_secs(15);
/// How often the time zone of the computer is read while a time of the day has to come: whoever travels finds
/// nine o'clock where the clock on the wall has it.
pub(crate) const ZONE_EVERY: Duration = Duration::from_secs(600);
/// How long an engine may take to say that it knows which runs nobody attends.
const UNATTENDED_WITHIN: Duration = Duration::from_secs(10);

/// The schedules a new automation can be made with: every hour, every day and every week from the
/// moment it is made.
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

/// A change of an automation a window writes and has not saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskDraft {
    pub(crate) id: AutomationId,
    pub(crate) name: String,
    pub(crate) prompt: String,
    /// Which of the two the page's text field holds now.
    pub(crate) field: TaskField,
    /// The schedules on offer: the one it has, then those of a new automation.
    pub(crate) schedules: Vec<ScheduleSpec>,
    /// Index of the chosen one.
    pub(crate) schedule: usize,
    /// What the text field held for a new automation, given back when the change is done.
    pub(crate) set_aside: String,
}

impl TaskDraft {
    fn of(task: &AutomationTask, set_aside: String) -> Self {
        let mut schedules = NEW_SCHEDULES.to_vec();
        let schedule = schedules.iter().position(|offered| *offered == task.schedule).unwrap_or_else(|| {
            schedules.insert(0, task.schedule.clone());
            0
        });
        let (id, name, prompt) = (task.id.clone(), task.name.clone(), task.prompt.clone());
        Self { id, name, prompt, field: TaskField::Instructions, schedules, schedule, set_aside }
    }

    /// The text the page's field stands for.
    pub(crate) fn text(&mut self) -> &mut String {
        match self.field {
            TaskField::Name => &mut self.name,
            TaskField::Instructions => &mut self.prompt,
        }
    }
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

/// Nothing is known to have arrived.
fn unanswered() -> MutationFailure<EngineRefusal> {
    MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport }
}

/// Stands in for the engine while none is connected: nothing reaches it, and a probe says so.
struct NoEngine;

impl AutomationEnginePort for NoEngine {
    fn stage(&self, _: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(unanswered())
    }

    fn steer(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(unanswered())
    }

    fn cancel(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(unanswered())
    }

    fn probe(&self, _: &StagedPromptRef) -> StagedProbe {
        StagedProbe::Unreachable { cause: AmbiguousCause::Transport }
    }
}

/// One engine the registry runs: a later one in its place has a later generation.
type RunningEngine = (ResourceKey, LeaseGeneration);

/// The list of unattended runs an engine was handed last.
struct Told {
    engine: RunningEngine,
    runs: Vec<UnattendedRun>,
    /// It said that it works by them.
    confirmed: bool,
}

type ToldLast = Arc<Mutex<Option<Told>>>;

/// Hands the engine the list of the runs nobody attends. It is the engine of the conversations too, so
/// what the windows hear of it goes by the same list.
struct UnattendedList<'a> {
    engine: &'a dyn AutomationEnginePort,
    /// The engine behind it. `None` for one that is always there: it has no extension that would ask
    /// anybody.
    on_demand: Option<&'a Arc<LazyEngine>>,
    demand: EngineDemand,
    told: &'a ToldLast,
}

impl UnattendedList<'_> {
    /// From here on no window hears of `runs`, and of every other session as ever.
    fn keep_from_windows(&self, runs: &[UnattendedRun]) {
        if let Some(engine) = self.on_demand {
            let of = |run: &UnattendedRun| (run.staged.session_id.clone(), run.workspace_directory.clone());
            engine.attend_all_but(runs.iter().map(of).collect());
        }
    }

    /// Hands `engine` the list through `send` unless it was handed that one already. Whether it works
    /// by it.
    fn publish(
        &self,
        engine: RunningEngine,
        runs: &[UnattendedRun],
        limit: Duration,
        send: impl FnOnce(Vec<UnattendedSession>, Duration) -> UnattendedDelivery,
    ) -> bool {
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        let last = told.as_ref().filter(|told| told.engine == engine);
        // An engine that was told nothing knows of no run.
        let (same, confirmed) = last.map_or((runs.is_empty(), true), |told| (told.runs == runs, told.confirmed));
        if same && (confirmed || limit.is_zero()) {
            return confirmed;
        }
        let sessions = runs.iter().map(|UnattendedRun { staged, .. }| UnattendedSession {
            session_id: staged.session_id.as_str().to_owned(),
            agent: Some(String::from(AUTOMATIC_AGENT)),
            prompt_id: staged.message_id.as_str().to_owned(),
        });
        let delivery = send(sessions.collect(), limit);
        let confirmed = delivery == UnattendedDelivery::Acknowledged;
        if delivery != UnattendedDelivery::NotDelivered {
            *told = Some(Told { engine, runs: runs.to_vec(), confirmed });
        }
        confirmed
    }

    /// Runs `call` on an engine that works by `runs`: the one that runs, or one started for it. It is
    /// held from before it is told of them until `call` is done, so `call` reaches no other engine.
    /// `None` when it did not confirm them and their projects or is gone; `call` was not run then.
    fn on_confirmed<T>(
        &self,
        engine: &LazyEngine,
        runs: &[UnattendedRun],
        call: impl FnOnce(&EngineRuntimePorts) -> T,
    ) -> Option<T> {
        let held = engine.request_blocking(LeaseOwner::Application, self.demand).ok()?;
        let answer = self.on_held(engine, &held, runs, call);
        engine.give_back(held);
        answer
    }

    fn on_held<T>(
        &self,
        engine: &LazyEngine,
        held: &HeldEngine,
        runs: &[UnattendedRun],
        call: impl FnOnce(&EngineRuntimePorts) -> T,
    ) -> Option<T> {
        // The key is that of the account signed in now, so an engine of an earlier one is not in use.
        let in_use = || {
            let key = engine.key(self.demand.purpose).ok()?;
            let occupied = engine.registry().occupy_under(&key, held.lease(), IdleBlocker::InFlight)?;
            Some((key, occupied))
        };
        let ports = held.ports();
        if ports.live.extension_active() {
            let (key, _asked) = in_use()?;
            let send = |sessions, limit| ports.live.publish_unattended(sessions, limit);
            if !self.publish((key, held.lease().generation), runs, UNATTENDED_WITHIN, send) {
                return None;
            }
            // The extension is also what changes the fence of an engine that runs.
            if !open_projects(ports, runs) {
                return None;
            }
        }
        // The account may have changed while the engine took its time to answer.
        let _called = in_use()?;
        Some(call(ports))
    }
}

/// Opens the project of every one of `runs` in the fence of the engine behind `ports`, which costs nothing
/// where it is open already: a run works in the project it was made in, whichever one a window opened
/// since. Whether the engine is sure of all of them. A project that cannot be opened, because it is gone
/// or protected, keeps no run back: the run finds out what it may do there as any other turn does.
fn open_projects(ports: &EngineRuntimePorts, runs: &[UnattendedRun]) -> bool {
    let projects: BTreeSet<&CanonicalDirectory> =
        runs.iter().filter_map(|run| run.workspace_directory.as_ref()).collect();
    projects
        .into_iter()
        .all(|project| ports.live.open_directory(project, FENCE_REVISION) != DirectoryOpened::Unconfirmed)
}

impl UnattendedRunsPort for UnattendedList<'_> {
    fn confirm(&self, runs: &[UnattendedRun]) -> Option<Box<dyn AutomationEnginePort + '_>> {
        self.keep_from_windows(runs);
        if let Some(on_demand) = self.on_demand {
            self.on_confirmed(on_demand, runs, |_| ())?;
        }
        Some(Box::new(ConfirmedEngine { list: self, runs: runs.to_vec() }))
    }

    fn tell(&self, runs: &[UnattendedRun]) {
        self.keep_from_windows(runs);
        let Some(engine) = self.on_demand else { return };
        let purpose = self.demand.purpose;
        let running = engine.key(purpose).ok().and_then(|key| {
            let slot = engine.registry().view(&key).filter(|slot| slot.state() == RuntimeState::Ready)?;
            Some((key, slot.generation))
        });
        if let Some(running) = running {
            let send = |sessions, limit| engine.publish_unattended(purpose, sessions, limit);
            self.publish(running, runs, Duration::ZERO, send);
        }
    }
}

/// The engine that works by `runs`. Each call holds the engine it reaches and has it confirm them
/// first, which costs nothing while it is the one that did before.
struct ConfirmedEngine<'a> {
    list: &'a UnattendedList<'a>,
    runs: Vec<UnattendedRun>,
}

impl AutomationEnginePort for ConfirmedEngine<'_> {
    fn stage(&self, request: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
        let Some(engine) = self.list.on_demand else { return self.list.engine.stage(request) };
        let staged = self.list.on_confirmed(engine, &self.runs, |ports| {
            let staged = ports.automation.stage(request);
            if !matches!(staged, Err(MutationFailure::Definite { .. })) {
                // The run keeps the engine until it is settled.
                engine.turn_started_in(&request.staged.session_id, ports.generation);
            }
            staged
        });
        staged.unwrap_or_else(|| Err(unanswered()))
    }

    fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        let Some(engine) = self.list.on_demand else { return self.list.engine.steer(staged) };
        let steered = self.list.on_confirmed(engine, &self.runs, |ports| {
            let steered = ports.automation.steer(staged);
            if steered.is_ok() {
                engine.turn_started_in(&staged.session_id, ports.generation);
            }
            steered
        });
        steered.unwrap_or_else(|| Err(unanswered()))
    }

    fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        self.list.engine.cancel(staged)
    }

    fn probe(&self, staged: &StagedPromptRef) -> StagedProbe {
        self.list.engine.probe(staged)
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
    /// When the time zone was last read.
    zone_read: Option<MonotonicInstant>,
    /// The system is being asked to start the application when something is due.
    registering: bool,
    /// What it was last asked for, and what it said.
    registered: Option<(Arc<WakePlan>, Result<(), SystemFailure>)>,
    /// Runs that ended and that the user has not been told of.
    ended: Vec<EndedRun>,
}

impl ScheduleWatch {
    fn watched(&self) -> MutexGuard<'_, Watched> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a turn of the schedule needs the engine for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScheduleNeed {
    /// Only a look at the time zone.
    Zone,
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

/// The system on its way to be told when to start the application. The next plan waits until this is dropped.
pub(crate) struct WakeTurn {
    pub(crate) plan: Arc<WakePlan>,
    watch: Arc<ScheduleWatch>,
}

impl WakeTurn {
    /// The system answered. A refusal stands until there is another plan or another start: whoever turned
    /// the jobs off in the settings of the system is not asked again and again.
    pub(crate) fn answered(&self, said: Result<(), SystemFailure>) {
        self.watch.watched().registered = Some((Arc::clone(&self.plan), said));
    }
}

impl Drop for WakeTurn {
    fn drop(&mut self) {
        self.watch.watched().registering = false;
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
    told: ToldLast,
    recovered: Vec<RecoveredRun>,
    /// The clock on the wall, as it was read last.
    zone: LocalZone,
    /// When the application has to be there; `None` while the ledger was not read or cannot be: nobody knows
    /// then what is due.
    wakes: Option<Arc<WakePlan>>,
    watch: Arc<ScheduleWatch>,
    writing: WindowsWriting,
}

/// What a scheduled run needs its engine for.
const SCHEDULED: EngineDemand = EngineDemand::automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
/// What a run the user starts needs it for.
const BY_HAND: EngineDemand = EngineDemand::automation(ActivationPolicy::OnDemand, ActivationReason::UserAction);

/// What a window writes on the automations page.
#[derive(Debug, Default)]
struct Writing {
    /// The schedule of the automation it is about to make, as an index into [`NEW_SCHEDULES`].
    schedule: usize,
    change: Option<TaskDraft>,
}

/// What each window writes. Every copy of the state shares it.
type WindowsWriting = Arc<Mutex<BTreeMap<WindowId, Writing>>>;

/// A copy of the automation state for reading: pages and snapshots read it while a change may be
/// running on the host's background worker, so drawing never waits for the ledger.
#[derive(Clone, Debug)]
pub struct AutomationView {
    service: Result<AutomationService, DomainError>,
    recovered: Vec<RecoveredRun>,
    zone: LocalZone,
    wakes: Option<Arc<WakePlan>>,
    watch: Arc<ScheduleWatch>,
    writing: WindowsWriting,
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
            told: ToldLast::default(),
            recovered: Vec::new(),
            zone: LocalZone::default(),
            wakes: None,
            watch: Arc::default(),
            writing: Arc::default(),
        }
    }

    /// Reads the ledger and reconciles every unfinished run read-only. With an engine that starts on
    /// demand, only an unfinished run starts it.
    pub(crate) fn restore(&mut self, ids: &dyn IdMintPort, clock: &dyn ClockPort) {
        self.service = AutomationService::load(self.storage.as_ref());
        self.zone = LocalZone::default();
        let recovers = self.engine.is_some();
        let recovered = self.with(false, ids, clock, |service, ctx| {
            Ok(if recovers { service.recover_on_startup(ctx) } else { Vec::new() })
        });
        self.recovered = recovered.unwrap_or_default();
        self.plan_wakes();
    }

    /// Works out when the application has to be there, after the automations or the clock on the wall
    /// changed.
    fn plan_wakes(&mut self) {
        self.wakes = self.service.as_ref().ok().map(|service| Arc::new(WakePlan::of(service.tasks(), &self.zone)));
    }

    /// Reads the time zone of the computer. In another one, what has a time of the day moves with it.
    pub(crate) fn read_zone(&mut self, ids: &dyn IdMintPort, clock: &dyn ClockPort) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |_, _| Ok(()))
    }

    /// Whether an automation is switched on, so the schedule has something to run.
    pub(crate) fn has_enabled_schedule(&self) -> bool {
        self.service.as_ref().is_ok_and(|service| service.snapshot().tasks.iter().any(|task| task.enabled))
    }

    /// Reads the ledger again after the data root was emptied: whatever it holds now is the state,
    /// and nothing is written. No change of an automation that was there before survives.
    pub fn reload(&mut self) {
        self.service = AutomationService::load(self.storage.as_ref());
        self.writing.lock().unwrap_or_else(PoisonError::into_inner).clear();
        self.recovered.clear();
        self.plan_wakes();
    }

    /// A copy of the current state for readers.
    pub fn view(&self) -> AutomationView {
        AutomationView {
            service: self.service.clone(),
            recovered: self.recovered.clone(),
            zone: self.zone.clone(),
            wakes: self.wakes.clone(),
            watch: Arc::clone(&self.watch),
            writing: Arc::clone(&self.writing),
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
        let on_demand = self.on_demand.as_ref();
        let unattended = UnattendedList { engine, on_demand, demand: SCHEDULED, told: &self.told };
        let zone = LocalZone::read(clock);
        self.watch.watched().zone_read = Some(clock.monotonic());
        let storage = self.storage.as_ref();
        let ctx = AutomationContext { engine, unattended: &unattended, storage, ids, clock, zone: &zone };
        if zone != self.zone {
            service.moved_to_zone(&ctx);
        }
        let done = act(service, &ctx);
        self.zone = zone;
        self.watch.watched().ended.extend(service.take_ended());
        // One that is not read yet goes on to be read.
        if self.wakes.is_some() {
            self.plan_wakes();
        }
        Ok(done?)
    }

    /// Adds or replaces a task. One that is replaced stays in its project.
    pub fn upsert(
        &mut self,
        task: AutomationTask,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.upsert_task(task, ctx))
    }

    /// Adds a task whose runs work in `project`, `None` for the engine's own folder, and are handled as
    /// `options` say.
    pub(crate) fn create(
        &mut self,
        task: AutomationTask,
        project: Option<CanonicalDirectory>,
        options: TaskOptions,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.upsert_task_in(task, project, options, ctx))
    }

    /// Pauses all tasks or lets them go on.
    pub(crate) fn set_paused(
        &mut self,
        paused: bool,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.set_paused(paused, ctx))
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
        let by_hand = on_demand.automation(BY_HAND.policy, BY_HAND.reason);
        let told = Arc::clone(&self.told);
        let unattended = UnattendedList { engine: &by_hand, on_demand: Some(&on_demand), demand: BY_HAND, told: &told };
        let begun = self.with(true, ids, clock, |service, ctx| {
            service.run_now(id, &AutomationContext { engine: &by_hand, unattended: &unattended, ..*ctx })
        });
        self.close_ended(ids, clock);
        begun
    }

    /// Changes a task as the user asked. A run it already has goes on.
    pub fn update(
        &mut self,
        id: &AutomationId,
        edit: TaskEdit,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.update_task(id, edit, ctx))
    }

    /// Removes a task from the ledger, which needs no engine. A run of it that has not ended is stopped
    /// by the next turn of the schedule, which is due at once.
    pub fn delete(
        &mut self,
        id: &AutomationId,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.delete_task(id, ctx))?;
        self.watch.watched().followed = None;
        Ok(())
    }

    /// One turn of the schedule: looks up every unfinished run, so one that has ended no longer
    /// stands in the way, then starts every due slot. A cloud job in `abandoned` is not waited for.
    pub(crate) fn run_schedule(
        &mut self,
        owner: &RootOwnership,
        abandoned: &BTreeSet<CloudJobId>,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(true, ids, clock, |service, ctx| Ok(service.follow(abandoned, ctx)))?;
        self.watch.watched().followed = Some(clock.monotonic());
        self.tick(owner, ids, clock).map(|_| ())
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

    /// The engine a run held may be reclaimed once the run is over, however it ended. Only then does the
    /// ledger let go of the runs of a removed task.
    fn close_ended(&mut self, ids: &dyn IdMintPort, clock: &dyn ClockPort) {
        self.release_ended();
        self.with(false, ids, clock, |service, ctx| {
            service.forget_deleted(ctx);
            Ok(())
        })
        .ok();
    }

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

    /// Starts every due slot. Two processes that read one ledger would both find it due, so only the one
    /// process of the data root does, which `_owner` proves.
    pub fn tick(
        &mut self,
        _owner: &RootOwnership,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<usize, AutomationError> {
        let started = self.with(true, ids, clock, |service, ctx| service.tick(ctx).map(|report| report.started.len()));
        self.close_ended(ids, clock);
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
        self.close_ended(ids, clock);
        phase
    }

    pub fn cancel(
        &mut self,
        run: &AutomationRunId,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<RunPhase, AutomationError> {
        let phase = self.with(true, ids, clock, |service, ctx| service.cancel(run, ctx));
        self.close_ended(ids, clock);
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
        self.writing().get(&window).map(|writing| writing.schedule).unwrap_or_default()
    }

    /// `window` chose the schedule at `index` of [`NEW_SCHEDULES`].
    pub(crate) fn choose_schedule(&self, window: WindowId, index: usize) {
        self.writing().entry(window).or_default().schedule = index;
    }

    fn writing(&self) -> MutexGuard<'_, BTreeMap<WindowId, Writing>> {
        self.writing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `window` starts to change `task`. `typed` is what its text field holds now.
    pub(crate) fn start_change(&self, window: WindowId, task: &AutomationTask, typed: String) {
        let mut writing = self.writing();
        let change = &mut writing.entry(window).or_default().change;
        let set_aside = change.take().map_or(typed, |earlier| earlier.set_aside);
        *change = Some(TaskDraft::of(task, set_aside));
    }

    /// The change `window` writes, as it was left when its text field was last put away.
    pub(crate) fn change(&self, window: WindowId) -> Option<TaskDraft> {
        self.writing().get(&window)?.change.clone()
    }

    /// Goes on with `change`, or with none.
    pub(crate) fn put_change(&self, window: WindowId, change: Option<TaskDraft>) {
        self.writing().entry(window).or_default().change = change;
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
            watched.zone_read = None;
        }
        if watched.under_way || !rested(now, watched.failed, RETRY_AFTER) {
            return None;
        }
        let due = service.due_at(clock.now_utc(), &self.zone);
        // A slot that finds a run active needs to know whether that run has ended meanwhile.
        let look_up =
            service.has_unfinished() && (due != DueWork::Nothing || rested(now, watched.followed, FOLLOW_EVERY));
        let need = match due {
            DueWork::Start => ScheduleNeed::Start,
            _ if look_up => ScheduleNeed::LookUp,
            DueWork::Passed => ScheduleNeed::Ledger,
            DueWork::Nothing if service.goes_by_the_wall() && rested(now, watched.zone_read, ZONE_EVERY) => {
                ScheduleNeed::Zone
            }
            DueWork::Nothing => return None,
        };
        watched.under_way = true;
        Some((ScheduleTurn(Arc::clone(&self.watch)), need))
    }

    /// The system to be told when to start the application, when that is something else than it was told last.
    pub(crate) fn take_wakes(&self) -> Option<WakeTurn> {
        let plan = self.wakes.as_ref()?;
        let mut watched = self.watch.watched();
        if watched.registering || watched.registered.as_ref().is_some_and(|(told, _)| told == plan) {
            return None;
        }
        watched.registering = true;
        Some(WakeTurn { plan: Arc::clone(plan), watch: Arc::clone(&self.watch) })
    }

    /// The runs that ended since this was asked last.
    pub(crate) fn take_ended(&self) -> Vec<EndedRun> {
        std::mem::take(&mut self.watch.watched().ended)
    }

    /// Whether nothing is left to do now: no run is on its way and nothing is due.
    pub(crate) fn is_at_rest(&self, clock: &dyn ClockPort) -> bool {
        let Ok(service) = &self.service else { return true };
        !service.has_unfinished() && service.due_at(clock.now_utc(), &self.zone) == DueWork::Nothing
    }

    /// Whether a run has not ended.
    pub(crate) fn has_unfinished(&self) -> bool {
        self.service.as_ref().is_ok_and(AutomationService::has_unfinished)
    }

    /// The clock on the wall, as it was read last.
    pub(crate) const fn zone(&self) -> &LocalZone {
        &self.zone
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
