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

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_automation::{
    AUTOMATIC_AGENT, AutomationContext, AutomationEnginePort, AutomationService, AutomationStoragePort, AutomationTask,
    BeginOutcome, DomainError, DueWork, EndedRun, EngineRefusal, LinkedCloudJob, LocalZone, ModelPayer, Question, Ran,
    RecoveredRun, RunFailureReason, RunPhase, RunRecord, RunWaitReason, ScheduleDecision, Snapshot, StageRequest,
    StagedProbe, StartFacts, Summary, TaskEdit, TaskOptions, TurnOutcome, UnattendedRun, UnattendedRunsPort,
};
use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, AutomationId, AutomationRunId, CanonicalDirectory, CloudJobId, PreviewResourceRef,
    SessionId, StagedPromptRef,
};
use codepuppy_contracts::models::{EngineModelRef, ProviderId};
use codepuppy_contracts::ports::{ClockPort, IdMintPort, MonotonicInstant};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::primitives::{AmbiguousCause, LeaseGeneration, LeaseOwner, MutationFailure};
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason, RuntimeState};
use codepuppy_contracts::system::SystemFailure;
use codepuppy_engine::UnattendedDelivery;
use codepuppy_engine::sidecar_wire::UnattendedSession;
use codepuppy_platform::{RootOwnership, WakeDetector};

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

fn map_payer(provider: &ProviderId) -> ModelPayer {
    match codepuppy_models::Payer::of(provider) {
        codepuppy_models::Payer::Platform => ModelPayer::Platform,
        codepuppy_models::Payer::User => ModelPayer::User,
    }
}

/// Hands the engine the list of the runs nobody attends. It is the engine of the conversations too, so
/// what the windows hear of it goes by the same list.
struct UnattendedList<'a> {
    engine: &'a dyn AutomationEnginePort,
    /// The engine behind it. `None` for one that is always there: it has no extension that would ask
    /// anybody.
    on_demand: Option<&'a Arc<LazyEngine>>,
    demand: EngineDemand,
    told: &'a ToldLast,
    /// What the desktop itself asks a model, beside the runs of the ledger.
    questions: &'a [UnattendedRun],
    watch: &'a ScheduleWatch,
    account_epoch: Option<AccountEpoch>,
    facts: StartFacts,
}

impl UnattendedList<'_> {
    /// Whether the signed-in account or its epoch moved since this operation was handed over.
    fn account_changed(&self) -> bool {
        let watched = self.watch.watched();
        let watched_moved = (watched.account_epoch.is_some()
            && self.account_epoch.is_some()
            && watched.account_epoch != self.account_epoch)
            || watched.facts.account != self.facts.account;
        drop(watched);
        watched_moved
            || self
                .on_demand
                .zip(self.account_epoch)
                .is_some_and(|(engine, expected)| engine.current_account_epoch() != expected)
    }

    /// `runs` and the questions: nobody attends those either.
    fn with_questions(&self, runs: &[UnattendedRun]) -> Vec<UnattendedRun> {
        runs.iter().chain(self.questions).cloned().collect()
    }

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
        if self.account_changed() {
            return None;
        }
        let held = match self.account_epoch {
            Some(epoch) => engine.request_blocking_for(LeaseOwner::Application, self.demand, epoch).ok()?,
            None => engine.request_blocking(LeaseOwner::Application, self.demand).ok()?,
        };
        let answer = (!self.account_changed()).then(|| self.on_held(engine, &held, runs, call)).flatten();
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
            if self.account_changed() {
                return None;
            }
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
    fn takes_runs(&self) -> bool {
        self.on_demand.is_none_or(|engine| !engine.is_outdated_at_work(self.demand))
    }

    fn confirm(&self, runs: &[UnattendedRun]) -> Option<Box<dyn AutomationEnginePort + '_>> {
        let runs = self.with_questions(runs);
        self.keep_from_windows(&runs);
        if let Some(on_demand) = self.on_demand {
            self.on_confirmed(on_demand, &runs, |_| ())?;
        }
        // The user may have changed something just now, or since a run was sent to this engine and has not begun.
        if !self.takes_runs() {
            return None;
        }
        Some(Box::new(ConfirmedEngine { list: self, runs }))
    }

    fn tell(&self, runs: &[UnattendedRun]) {
        let runs = &self.with_questions(runs);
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

    fn current_account(&self) -> Option<AccountId> {
        self.facts.account.clone()
    }

    fn default_model(&self) -> Option<EngineModelRef> {
        self.facts.default_model.clone()
    }

    fn start_facts(&self) -> StartFacts {
        StartFacts { engine_takes_runs: self.takes_runs(), payer_of: map_payer, ..self.facts.clone() }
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
        if self.list.account_changed() {
            return Err(MutationFailure::definite(EngineRefusal::AccountChanged));
        }
        let Some(engine) = self.list.on_demand else { return self.list.engine.stage(request) };
        let staged = self.list.on_confirmed(engine, &self.runs, |ports| {
            engine.prepare(ports, request.workspace_directory.as_ref());
            let staged = ports.automation.stage(request);
            if !matches!(staged, Err(MutationFailure::Definite { .. })) {
                // The run keeps the engine until it is settled.
                engine.turn_started_in(&request.staged.session_id, ports.generation);
            }
            staged
        });
        staged.unwrap_or_else(|| {
            if self.list.account_changed() {
                Err(MutationFailure::definite(EngineRefusal::AccountChanged))
            } else {
                Err(unanswered())
            }
        })
    }

    fn ask(&self, question: &Question) -> Result<(), MutationFailure<EngineRefusal>> {
        let Some(engine) = self.list.on_demand else { return self.list.engine.ask(question) };
        let asked = self.list.on_confirmed(engine, &self.runs, |ports| {
            let asked = ports.automation.ask(question);
            if !matches!(asked, Err(MutationFailure::Definite { .. })) {
                engine.turn_started_in(&question.staged.session_id, ports.generation);
            }
            asked
        });
        asked.unwrap_or_else(|| Err(unanswered()))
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
    /// Since when a run is due that cannot ask for an engine yet, or when it was last put on record that it
    /// does not start.
    waits: Option<MonotonicInstant>,
    /// The system is being asked to start the application when something is due.
    registering: bool,
    /// What it was last asked for, and what it said.
    registered: Option<(Arc<WakePlan>, Result<(), SystemFailure>)>,
    /// Runs that ended and that the user has not been told of.
    ended: Vec<EndedRun>,
    /// The cloud is being asked how it keeps the automations.
    looking: bool,
    /// When it was last asked, and for which account.
    looked: Option<(AccountEpoch, MonotonicInstant)>,
    /// Nobody is signed in, because what is stored of the sign-in cannot be read.
    is_sign_in_unreadable: bool,
    /// Account epoch under which `facts` were observed.
    account_epoch: Option<AccountEpoch>,
    /// Start-admissibility facts handed into `codepuppy-automation`.
    facts: StartFacts,
}

impl ScheduleWatch {
    fn watched(&self) -> MutexGuard<'_, Watched> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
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

    /// The run that is due waits for prerequisites (account, balance, or models). Returns `(is_first, is_long)`:
    /// `is_first` is true when this wait just began; `is_long` is true once it has lasted at least [`RETRY_AFTER`].
    pub(crate) fn wait_state(&self, at: MonotonicInstant) -> (bool, bool) {
        let mut watched = self.0.watched();
        let is_first = watched.waits.is_none();
        let since = *watched.waits.get_or_insert(at);
        let is_long = rested(at, Some(since), RETRY_AFTER);
        if is_long {
            watched.waits = Some(at);
        }
        (is_first, is_long)
    }

    /// It has all that and asks for its engine.
    pub(crate) fn asks(&self) {
        self.0.watched().waits = None;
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

/// One look at how the cloud keeps the automations, on its way. The next one waits until this is dropped.
pub(crate) struct ScheduleLook(Arc<ScheduleWatch>);

impl Drop for ScheduleLook {
    fn drop(&mut self) {
        self.0.watched().looking = false;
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
    /// The ledger was read once.
    is_read: bool,
    storage: Box<dyn AutomationStoragePort>,
    /// The engine of scheduled runs and recovery.
    engine: Option<Arc<dyn AutomationEnginePort>>,
    /// The engine behind it when it starts on demand.
    on_demand: Option<Arc<LazyEngine>>,
    told: ToldLast,
    /// What the desktop itself asks a model now.
    questions: Vec<UnattendedRun>,
    recovered: Vec<RecoveredRun>,
    /// Clock used to refresh the real local timezone on reload without falling back to UTC+0.
    clock: Option<Arc<dyn ClockPort>>,
    /// The clock on the wall, as it was read last; `None` until read from a real clock.
    zone: Option<LocalZone>,
    /// When the application has to be there; `None` while the ledger was not read or cannot be: nobody knows
    /// then what is due.
    wakes: Option<Arc<WakePlan>>,
    watch: Arc<ScheduleWatch>,
}

/// What a scheduled run needs its engine for.
const SCHEDULED: EngineDemand = EngineDemand::automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
/// What a run the user starts needs it for.
const BY_HAND: EngineDemand = EngineDemand::automation(ActivationPolicy::OnDemand, ActivationReason::UserAction);

#[cfg(test)]
thread_local! {
    /// How often all the runs of a task were read for a page this thread drew.
    pub(super) static HISTORIES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A copy of the automation state for reading: pages and snapshots read it while a change may be
/// running on the host's background worker, so drawing never waits for the ledger.
#[derive(Clone, Debug)]
pub struct AutomationView {
    service: Result<AutomationService, DomainError>,
    /// What the pages of every window say of it, made once with the copy.
    summary: Arc<Summary>,
    questions: Vec<StagedPromptRef>,
    is_read: bool,
    recovered: Vec<RecoveredRun>,
    zone: Option<LocalZone>,
    wakes: Option<Arc<WakePlan>>,
    watch: Arc<ScheduleWatch>,
}

/// What became of a question to a model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Said(String),
    /// Its provider ended the turn because of what it is about.
    Blocked,
    Failed,
    /// The model is at it.
    Pending,
    /// Nobody can tell.
    Unheard,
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
            is_read: false,
            storage,
            engine,
            on_demand,
            told: ToldLast::default(),
            questions: Vec::new(),
            recovered: Vec::new(),
            clock: None,
            zone: None,
            wakes: None,
            watch: Arc::default(),
        }
    }

    /// Stores the host clock for off-thread zone reads (`restore`, `reload`, `read_zone`);
    /// never reads the timezone on the drawing thread.
    pub(crate) fn attach_clock(&mut self, clock: Arc<dyn ClockPort>) {
        self.clock = Some(clock);
    }

    /// Reads the real timezone from `clock` and stores it unconditionally so a damaged ledger never
    /// hides the host's timezone behind UTC+0.
    fn refresh_zone(&mut self, clock: &dyn ClockPort) -> LocalZone {
        let zone = LocalZone::read(clock);
        self.watch.watched().zone_read = Some(clock.monotonic());
        self.zone = Some(zone.clone());
        zone
    }

    /// Reads the ledger and reconciles every unfinished run read-only. With an engine that starts on
    /// demand, only an unfinished run starts it.
    pub(crate) fn restore(&mut self, ids: &dyn IdMintPort, clock: &dyn ClockPort) {
        self.service = AutomationService::load(self.storage.as_ref());
        self.is_read = true;
        self.refresh_zone(clock);
        let recovers = self.engine.is_some();
        let recovered = self.with(false, ids, clock, |service, ctx| {
            service.moved_to_zone(ctx);
            service.realign_schedules(ctx);
            Ok(if recovers { service.recover_on_startup(ctx) } else { Vec::new() })
        });
        self.recovered = recovered.unwrap_or_default();
        self.plan_wakes();
    }

    /// Works out when the application has to be there, after the automations or the clock on the wall
    /// changed. Before the ledger was read nobody knows what is due, so nothing is registered yet.
    fn plan_wakes(&mut self) {
        let Some(zone) = self.zone.as_ref().filter(|_| self.is_read) else {
            self.wakes = None;
            return;
        };
        self.wakes = self.service.as_ref().ok().map(|service| Arc::new(WakePlan::of(service.tasks(), zone)));
    }

    /// Reads the time zone of the computer. In another one, what has a time of the day moves with it.
    pub(crate) fn read_zone(&mut self, ids: &dyn IdMintPort, clock: &dyn ClockPort) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |_, _| Ok(()))
    }

    /// Whether an automation is switched on that is started here, so the schedule has something to run.
    pub(crate) fn has_enabled_schedule(&self) -> bool {
        let is_ours = |service: &AutomationService, task: &AutomationTask| service.cloud_place(&task.id).is_none();
        self.service.as_ref().is_ok_and(|service| service.tasks().any(|task| task.enabled && is_ours(service, task)))
    }

    /// Reads the ledger again after the data root was emptied: whatever it holds now is the state,
    /// and nothing is written. Re-reads the real timezone from the attached clock before planning wakes.
    pub fn reload(&mut self) {
        self.service = AutomationService::load(self.storage.as_ref());
        self.is_read = true;
        self.recovered.clear();
        if let Some(clock) = self.clock.clone() {
            self.refresh_zone(clock.as_ref());
        }
        self.plan_wakes();
    }

    /// A copy of the current state for readers.
    pub fn view(&self) -> AutomationView {
        AutomationView {
            summary: Arc::new(self.service.as_ref().map(AutomationService::summary).unwrap_or_default()),
            service: self.service.clone(),
            questions: self.questions.iter().map(|question| question.staged.clone()).collect(),
            is_read: self.is_read,
            recovered: self.recovered.clone(),
            zone: self.zone.clone(),
            wakes: self.wakes.clone(),
            watch: Arc::clone(&self.watch),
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

    /// Changes what the ledger says, which needs no engine.
    pub(crate) fn in_ledger<T>(
        &mut self,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
        act: impl FnOnce(&mut AutomationService, &AutomationContext<'_>) -> Result<T, DomainError>,
    ) -> Result<T, AutomationError> {
        self.with(false, ids, clock, act)
    }

    fn with<T>(
        &mut self,
        needs_engine: bool,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
        act: impl FnOnce(&mut AutomationService, &AutomationContext<'_>) -> Result<T, DomainError>,
    ) -> Result<T, AutomationError> {
        let previous_zone = self.zone.clone();
        let zone = self.refresh_zone(clock);
        let service = self.service.as_mut().map_err(|error| AutomationError::LedgerUnreadable(error.clone()))?;
        let engine: &dyn AutomationEnginePort = match &self.engine {
            Some(engine) => engine.as_ref(),
            None if needs_engine => return Err(AutomationError::EngineOffline),
            None => &NoEngine,
        };
        let on_demand = self.on_demand.as_ref();
        let (told, questions, watch) = (&self.told, self.questions.as_slice(), self.watch.as_ref());
        let (is_sign_in_unreadable, account_epoch, facts) = {
            let watched = self.watch.watched();
            let epoch = watched.account_epoch.or_else(|| on_demand.map(|engine| engine.current_account_epoch()));
            (watched.is_sign_in_unreadable, epoch, StartFacts { payer_of: map_payer, ..watched.facts.clone() })
        };
        let unattended =
            UnattendedList { engine, on_demand, demand: SCHEDULED, told, questions, watch, account_epoch, facts };
        let storage = self.storage.as_ref();
        let ctx = AutomationContext {
            engine,
            unattended: &unattended,
            storage,
            ids,
            clock,
            zone: &zone,
            is_sign_in_unreadable,
        };
        if previous_zone.as_ref() != Some(&zone) {
            service.moved_to_zone(&ctx);
        }
        let done = act(service, &ctx);
        self.watch.watched().ended.extend(service.take_ended());
        // Of a ledger nobody read yet nobody knows what is due.
        if self.is_read {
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
        let begun = self.by_hand(ids, clock, |service, ctx| service.run_now(id, ctx));
        self.close_ended(ids, clock);
        begun
    }

    /// [`Self::with`] on the engine the user asks for something now.
    fn by_hand<T>(
        &mut self,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
        act: impl FnOnce(&mut AutomationService, &AutomationContext<'_>) -> Result<T, DomainError>,
    ) -> Result<T, AutomationError> {
        let Some(on_demand) = self.on_demand.clone() else { return self.with(true, ids, clock, act) };
        let by_hand = on_demand.automation(BY_HAND.policy, BY_HAND.reason);
        let (told, questions, watch) = (Arc::clone(&self.told), self.questions.clone(), Arc::clone(&self.watch));
        let (account_epoch, facts) = {
            let watched = self.watch.watched();
            let epoch = watched.account_epoch.or_else(|| Some(on_demand.current_account_epoch()));
            (epoch, StartFacts { payer_of: map_payer, ..watched.facts.clone() })
        };
        let unattended = UnattendedList {
            engine: &by_hand,
            on_demand: Some(&on_demand),
            demand: BY_HAND,
            told: &told,
            questions: &questions,
            watch: &watch,
            account_epoch,
            facts,
        };
        self.with(true, ids, clock, |service, ctx| {
            act(service, &AutomationContext { engine: &by_hand, unattended: &unattended, ..*ctx })
        })
    }

    /// Asks a model `question`. An engine that starts on demand is held by the caller already. One it could
    /// not be asked leaves nothing behind.
    pub(crate) fn ask(
        &mut self,
        question: &Question,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        let Question { staged, workspace_directory, .. } = question.clone();
        self.questions.push(UnattendedRun { staged, workspace_directory });
        let asked = self.by_hand(ids, clock, |service, ctx| {
            let model =
                question.model.clone().or_else(|| ctx.unattended.default_model()).ok_or(DomainError::InvalidState)?;
            let engine = ctx.unattended.confirm(&service.unattended()).ok_or(DomainError::UnattendedUnconfirmed)?;
            let resolved = Question { model: Some(model), ..question.clone() };
            match engine.ask(&resolved) {
                Err(MutationFailure::Definite { .. }) => Err(DomainError::InvalidState),
                // Without an answer it is looked up.
                Ok(()) | Err(MutationFailure::Ambiguous { .. }) => Ok(()),
            }
        });
        if asked.is_err() {
            self.end_question(&question.staged, ids, clock);
        }
        asked
    }

    /// What became of the question `staged`.
    pub(crate) fn answer(&self, staged: &StagedPromptRef) -> Answer {
        let Some(engine) = &self.engine else { return Answer::Failed };
        match engine.probe(staged) {
            StagedProbe::Pending { .. } | StagedProbe::Running { .. } => Answer::Pending,
            StagedProbe::Unreachable { .. } => Answer::Unheard,
            StagedProbe::Finished { outcome: TurnOutcome::Completed { report }, .. } => {
                engine.report_text(staged, &report).map_or(Answer::Failed, Answer::Said)
            }
            StagedProbe::Finished { outcome: TurnOutcome::BlockedByModeration, .. } => Answer::Blocked,
            StagedProbe::Absent | StagedProbe::Finished { .. } => Answer::Failed,
        }
    }

    /// Ends the question `staged`, answered or not, and takes its session away.
    pub(crate) fn end_question(&mut self, staged: &StagedPromptRef, ids: &dyn IdMintPort, clock: &dyn ClockPort) {
        if let Some(engine) = &self.engine {
            if self.answer(staged) == Answer::Pending {
                engine.cancel(staged).ok();
            }
            // One that stays is on no list either, and what is said in it reaches nobody.
            let _gone = engine.remove(staged) || engine.remove(staged);
        }
        self.questions.retain(|question| question.staged != *staged);
        if let Some(on_demand) = &self.on_demand {
            on_demand.work_settled(&staged.session_id);
        }
        self.with(false, ids, clock, |service, ctx| {
            ctx.unattended.tell(&service.unattended());
            Ok(())
        })
        .ok();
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

    /// Puts on record that what was due at `at` got no engine because of `reason`. It stays due.
    pub(crate) fn record_unstarted(
        &mut self,
        at: UtcTimestamp,
        reason: RunFailureReason,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.record_unstarted(at, reason, ctx))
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

    /// A run whose turn has not begun does not keep an engine it is not to run on either.
    fn release_ended(&self) {
        let (Some(on_demand), Ok(service)) = (&self.on_demand, &self.service) else { return };
        let held = on_demand.running_turns();
        if held.is_empty() {
            return;
        }
        let leaves = on_demand.is_outdated_at_work(SCHEDULED);
        let is_over = |run: &RunRecord| run.phase.is_terminal() || (leaves && run.phase == RunPhase::Staged);
        for run in
            service.snapshot().runs.into_iter().filter(is_over).filter(|run| held.contains(&run.staged.session_id))
        {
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

    pub fn stop(
        &mut self,
        run: &AutomationRunId,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<RunPhase, AutomationError> {
        let phase = self.with(false, ids, clock, |service, ctx| service.stop(run, ctx))?;
        let mut watched = self.watch.watched();
        // Whoever has it is asked at once, also when nobody answered a moment ago.
        (watched.followed, watched.failed) = (None, None);
        Ok(phase)
    }

    /// The report of a finished run, to open read-only; reopening never runs anything again.
    pub fn open_report(&self, run: &AutomationRunId) -> Result<PreviewResourceRef, AutomationError> {
        self.view().open_report(run)
    }
}

impl AutomationView {
    /// What the desktop itself asks a model now.
    pub(crate) fn questions(&self) -> &[StagedPromptRef] {
        &self.questions
    }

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

    /// What the pages say of the automations, or `None` while the ledger is unreadable.
    pub(crate) fn summary(&self) -> Option<&Summary> {
        self.service.as_ref().ok().map(|_| &*self.summary)
    }

    /// All the runs of a task, the newest first, for the table that lists them. What else is said of them is in
    /// [`Self::summary`].
    pub(crate) fn runs_of(&self, id: &AutomationId) -> Vec<Ran<'_>> {
        #[cfg(test)]
        HISTORIES_READ.with(|read| read.set(read.get() + 1));
        self.service.as_ref().map(|service| service.runs_of(id)).unwrap_or_default()
    }

    /// Whether the ledger was read, so that what is not in it is not there.
    pub(crate) const fn is_read(&self) -> bool {
        self.is_read
    }

    /// Updates the start-admissibility facts handed from the host into `codepuppy-automation`.
    pub(crate) fn sync_context(&self, epoch: AccountEpoch, is_sign_in_unreadable: bool, facts: StartFacts) {
        let mut watched = self.watch.watched();
        watched.account_epoch = Some(epoch);
        watched.is_sign_in_unreadable = is_sign_in_unreadable;
        watched.facts = StartFacts { payer_of: map_payer, ..facts };
    }

    /// Why `run` is waiting right now, decided by `codepuppy-automation` from the synced facts.
    pub(crate) fn run_wait_reason(
        &self,
        service: &AutomationService,
        run: &RunRecord,
        now: UtcTimestamp,
        instant: MonotonicInstant,
    ) -> Option<RunWaitReason> {
        let facts = StartFacts { payer_of: map_payer, ..self.watch.watched().facts.clone() };
        service.run_wait_reason(run, now, instant, &facts)
    }

    /// Why the system does not start the application when something is due, if it does not.
    pub(crate) fn wakes_refused(&self) -> Option<SystemFailure> {
        self.watch.watched().registered.as_ref().and_then(|(_, said)| said.err())
    }

    /// Why nothing can run while the ledger is unreadable.
    pub(crate) fn readable(&self) -> Result<(), AutomationError> {
        self.service.as_ref().map(|_| ()).map_err(|error| AutomationError::LedgerUnreadable(error.clone()))
    }

    /// The next turn of the schedule, when there is something to do now and no turn is under way.
    /// Reads the clock and this copy only. After a sleep, a jump of the wall clock or when `woke`,
    /// runs are looked up and a failed start is tried again at once.
    pub(crate) fn take_turn(&self, clock: &dyn ClockPort, woke: bool) -> Option<(ScheduleTurn, ScheduleDecision)> {
        if !self.is_read {
            return None;
        }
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
        let Some(zone) = self.zone.as_ref() else {
            watched.under_way = true;
            return Some((ScheduleTurn(Arc::clone(&self.watch)), ScheduleDecision::Zone));
        };
        let facts = StartFacts { payer_of: map_payer, ..watched.facts.clone() };
        let looks_again = rested(now, watched.followed, FOLLOW_EVERY);
        let zone_rested = rested(now, watched.zone_read, ZONE_EVERY);
        let need = service.decide_schedule(clock, zone, looks_again, zone_rested, &facts)?;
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
        let Some(zone) = self.zone.as_ref() else { return false };
        let account = self.watch.watched().facts.account.clone();
        !service.has_unfinished() && service.due_at_for(clock, zone, account.as_ref()) == DueWork::Nothing
    }

    /// Whether a run that was sent has not ended.
    pub(crate) fn has_unfinished(&self) -> bool {
        self.service.as_ref().is_ok_and(AutomationService::has_unfinished)
    }

    /// The clock on the wall, as it was read last; `None` until read from a real clock.
    pub(crate) fn zone(&self) -> Option<&LocalZone> {
        self.zone.as_ref()
    }

    /// The cloud jobs unfinished runs wait for.
    pub(crate) fn awaited_cloud_jobs(&self) -> Vec<CloudJobId> {
        self.service.as_ref().map_or_else(|_| Vec::new(), |service| service.awaited_cloud_jobs().cloned().collect())
    }

    /// The cloud jobs that are to end with the runs that started them.
    pub(crate) fn unwanted_cloud_jobs(&self) -> Vec<CloudJobId> {
        self.service.as_ref().map_or_else(|_| Vec::new(), |service| service.unwanted_cloud_jobs().cloned().collect())
    }

    /// The next look at how the cloud keeps the automations of the account of `epoch`, unless one is on its way
    /// or was taken less than `pause` ago.
    pub(crate) fn take_schedule_look(
        &self,
        clock: &dyn ClockPort,
        epoch: AccountEpoch,
        pause: Duration,
    ) -> Option<ScheduleLook> {
        let now = clock.monotonic();
        let mut watched = self.watch.watched();
        let last = watched.looked.filter(|(of, _)| *of == epoch).map(|(_, at)| at);
        if watched.looking || !rested(now, last, pause) {
            return None;
        }
        (watched.looking, watched.looked) = (true, Some((epoch, now)));
        Some(ScheduleLook(Arc::clone(&self.watch)))
    }

    /// The next look does not wait for a pause.
    pub(crate) fn look_at_schedules_now(&self) {
        self.watch.watched().looked = None;
    }

    pub(crate) fn is_looking_at_schedules(&self) -> bool {
        self.watch.watched().looking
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
