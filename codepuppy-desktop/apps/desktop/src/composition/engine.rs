//! The engine as an on-demand resource (ADR-059, design §4.9 RT-04, RT-07, RT-10).
//!
//! Nothing here starts at launch. [`LazyEngine`] registers an [`EngineActivatorPort`] as the driver
//! of the engine category and implements every engine port of the domains over it: the first call
//! that needs the engine starts it once for everybody who is waiting, later calls find it ready,
//! and it is reclaimed when no turn, request or recovery holds it.
//!
//! The adapter that knows how to start and speak to an engine plugs in through
//! [`EngineActivatorPort`] (it owns the whole instance) or, when the process handling of
//! [`CommandEngineActivator`] is enough, through [`EngineLauncher`].

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_automation::{AutomationEnginePort, EngineRefusal, StageRequest, StagedProbe};
use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalRequestId, EngineGeneration, EnginePurpose, MessageId, ServerOwner, SessionId,
    StagedPromptRef,
};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{
    AmbiguousCause, EpochFence, LeaseGeneration, LeaseOwner, MutationFailure, ResourceLease,
};
use codepuppy_contracts::runtime::{
    ActivationPolicy, ActivationReason, ActivationRecord, LifecycleScope, RuntimeState, StartupPhase,
};
use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot};
use codepuppy_engine::{EngineApproval, EngineLiveNotification, EngineReadError};
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
use codepuppy_permissions::ApprovalReplyPort;
use codepuppy_platform::{ProcessSpec, ProcessSupervisor, ReleaseOutcome, StopOutcome, SupervisedId};
use codepuppy_session::timeline::HistorySnapshot;
use codepuppy_session::{
    ControlFailure, EngineControl, EngineControlPort, PromptReceipt, PromptReconcilePort, PromptTransportPort,
    ReconcileOutcome, send_prepared,
};

use super::account_link::AccountLink;
use super::egress::EngineEgress;
use crate::runtime::resource_registry::{CancelFlag, DataRootKey, KeyBase, KeyPart, ScopeField};
use crate::runtime::{
    AcquireError, AcquireRequest, Acquisition, FenceChange, IdleBlocker, Leased, ResourceDriver, ResourceKey,
    ResourceKind, ResourceRegistry, RuntimeDiagnostics, StartContext, StartFailure, StopReport, ThreadExecutor,
    WaiterId, WaiterPoll,
};

/// How long one request waits for the engine to become ready.
pub const ENGINE_START_WAIT_MS: u32 = 60_000;

/// The registry of this host's on-demand resources. The engine is the one category with a driver;
/// every other category stays dormant until one is registered.
pub type HostResources = ResourceRegistry<EngineRuntimePorts>;

// ── the seam an engine adapter fills ─────────────────────────────────────────────────────────

/// Names one started engine to the activator that started it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EngineInstanceId(pub u64);

/// What one start is for.
#[derive(Clone, Debug)]
pub struct EngineStart {
    pub purpose: EnginePurpose,
    /// The account the engine works for. It is stopped when the account changes.
    pub account_epoch: AccountEpoch,
    /// The generation the new engine has; every start gets a later one.
    pub generation: EngineGeneration,
    /// Set when nobody waits for this start any more.
    pub cancel: CancelFlag,
}

/// The ports of one running engine, as the adapter that started it implements them.
#[derive(Clone)]
pub struct EngineRuntimePorts {
    pub instance: EngineInstanceId,
    pub generation: EngineGeneration,
    pub prompts: Arc<dyn codepuppy_session::Ports>,
    pub control: Arc<dyn EngineControlPort>,
    pub approvals: Arc<dyn ApprovalReplyPort>,
    pub registration: Arc<dyn RegistrationSource>,
    pub automation: Arc<dyn AutomationEnginePort>,
    pub live: Arc<dyn EngineLivePort>,
}

/// What a running engine says by itself, and the reads that make up for what its stream missed.
pub trait EngineLivePort: Send + Sync {
    /// The oldest notification nobody took yet, without waiting for one.
    fn next_notification(&self) -> Option<EngineLiveNotification>;
    /// The stored history of `session`. Waits for the engine, so never on the UI thread.
    fn history(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError>;
    /// The approvals `session` waits for. Waits for the engine, so never on the UI thread.
    fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError>;
}

/// What an engine holds of one session, read to catch up with it.
pub struct SessionRead {
    pub history: Result<HistorySnapshot, EngineReadError>,
    pub approvals: Result<Vec<EngineApproval>, EngineReadError>,
}

impl std::fmt::Debug for EngineRuntimePorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineRuntimePorts")
            .field("instance", &self.instance)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

/// Starts, stops and leaves engines. Called off the UI thread only, once per instance.
pub trait EngineActivatorPort: Send + Sync {
    /// Who runs the engines of this activator: only a managed one is ever stopped.
    fn engine_owner(&self) -> ServerOwner;
    /// Starts (or connects to) an engine and returns when it answers.
    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure>;
    /// Stops an engine this process started and everything it started, within `within_ms`.
    fn deactivate_engine(&self, instance: EngineInstanceId, within_ms: u32) -> StopReport;
    /// Closes the connection to an engine someone else runs. It must not stop it.
    fn disconnect_engine(&self, instance: EngineInstanceId);
    /// Tells `watcher` from now on about every engine that ends without being asked to. An
    /// activator that cannot notice one has nothing to tell.
    fn watch_losses(&self, _watcher: Arc<dyn EngineLossWatcher>) {}
    /// Hands over the proxies its engines leave through, once, before the first start. An activator
    /// that does not fence its engines has no use for them.
    fn leave_through(&self, _egress: Arc<EngineEgress>) {}
    /// Hands over the account its engines call models as, once, before the first start. An activator
    /// that does not configure its engines has no use for it.
    fn call_models_as(&self, _account: Arc<AccountLink>) {}
}

/// Hears that the engine of a generation ended by itself. Called from the activator's own threads.
pub trait EngineLossWatcher: Send + Sync {
    fn engine_lost(&self, generation: EngineGeneration);
}

// ── an activator that runs the engine as a process of its own ────────────────────────────────

/// A child the launcher may talk to while it connects.
pub struct EngineChild<'a> {
    pub supervisor: &'a ProcessSupervisor,
    pub id: SupervisedId,
}

/// What the process handling below does not know: which command runs the engine and how to speak
/// to it once it runs.
pub trait EngineLauncher: Send + Sync {
    /// The command that runs a managed engine for `start`. Refusing here starts nothing.
    fn engine_command(&self, start: &EngineStart) -> Result<ProcessSpec, StartFailure>;
    /// Waits until the engine answers and returns its ports. `child` is `None` for an engine
    /// someone else runs.
    fn connect_engine(
        &self,
        start: &EngineStart,
        instance: EngineInstanceId,
        child: Option<EngineChild<'_>>,
    ) -> Result<EngineRuntimePorts, StartFailure>;
}

/// Runs engines as supervised children, or connects to one that already runs.
pub struct CommandEngineActivator {
    owner: ServerOwner,
    launcher: Arc<dyn EngineLauncher>,
    supervisor: ProcessSupervisor,
    next: AtomicU64,
    running: Mutex<BTreeMap<EngineInstanceId, SupervisedId>>,
}

impl CommandEngineActivator {
    /// Engines this process starts from the launcher's command, owns and stops.
    pub fn command(launcher: Arc<dyn EngineLauncher>) -> Self {
        Self::owned_by(ServerOwner::Managed, launcher)
    }

    /// An engine that already runs on this machine: connected to and left running.
    pub fn loopback(launcher: Arc<dyn EngineLauncher>) -> Self {
        Self::owned_by(ServerOwner::External, launcher)
    }

    fn owned_by(owner: ServerOwner, launcher: Arc<dyn EngineLauncher>) -> Self {
        Self {
            owner,
            launcher,
            supervisor: ProcessSupervisor::new(),
            next: AtomicU64::new(0),
            running: Mutex::new(BTreeMap::new()),
        }
    }

    /// Children and connections this activator holds now.
    pub fn supervised(&self) -> usize {
        self.supervisor.len()
    }

    fn running(&self) -> MutexGuard<'_, BTreeMap<EngineInstanceId, SupervisedId>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stop(&self, id: SupervisedId, within_ms: u32) -> StopReport {
        match self.supervisor.release(id, Duration::from_millis(u64::from(within_ms))) {
            Some(ReleaseOutcome::Stopped(StopOutcome::Unreaped)) => StopReport::Unconfirmed,
            Some(ReleaseOutcome::Stopped(_) | ReleaseOutcome::Disconnected) | None => StopReport::Released,
        }
    }
}

/// How long a child whose start failed gets to exit before it is killed.
const FAILED_START_GRACE_MS: u32 = 2_000;

impl EngineActivatorPort for CommandEngineActivator {
    fn engine_owner(&self) -> ServerOwner {
        self.owner.clone()
    }

    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        let instance = EngineInstanceId(self.next.fetch_add(1, Ordering::SeqCst).saturating_add(1));
        let id = if self.owner == ServerOwner::Managed {
            let spec = self.launcher.engine_command(start)?;
            self.supervisor.spawn_managed(&spec).map_err(|_| StartFailure::clean("engine-spawn-failed"))?
        } else {
            self.supervisor
                .track_external(self.owner.clone())
                .map_err(|_| StartFailure::clean("engine-owner-mismatch"))?
        };
        let child = (self.owner == ServerOwner::Managed).then_some(EngineChild { supervisor: &self.supervisor, id });
        let connected = self.launcher.connect_engine(start, instance, child);
        // A start nobody waits for any more is still returned: the registry disposes of it.
        match connected {
            Ok(ports) => {
                self.running().insert(instance, id);
                Ok(ports)
            }
            Err(failure) => Err(match self.stop(id, FAILED_START_GRACE_MS) {
                StopReport::Released => failure,
                StopReport::Unconfirmed => StartFailure { cleaned_up: false, ..failure },
            }),
        }
    }

    fn deactivate_engine(&self, instance: EngineInstanceId, within_ms: u32) -> StopReport {
        let known = self.running().remove(&instance);
        known.map_or(StopReport::Released, |id| self.stop(id, within_ms))
    }

    fn disconnect_engine(&self, instance: EngineInstanceId) {
        let known = self.running().remove(&instance);
        if let Some(id) = known {
            // Releasing an external server only forgets the connection.
            self.supervisor.release(id, Duration::ZERO);
        }
    }
}

/// The engine driver of the registry.
struct EngineDriver {
    activator: Arc<dyn EngineActivatorPort>,
    generations: Arc<Generations>,
}

impl ResourceDriver<EngineRuntimePorts> for EngineDriver {
    fn start_instance(&self, context: &StartContext) -> Result<EngineRuntimePorts, StartFailure> {
        let base = context.key.base();
        let (Some(purpose), Some(account_epoch)) = (base.purpose.known(), base.account_epoch.known()) else {
            return Err(StartFailure::clean("engine-key-incomplete"));
        };
        let start = EngineStart {
            purpose: *purpose,
            account_epoch: *account_epoch,
            generation: self.generations.next(),
            cancel: context.cancel.clone(),
        };
        self.generations.starting(start.generation, context);
        let ports = self.activator.activate_engine(&start).inspect_err(|_| self.generations.gone(start.generation))?;
        if *purpose == EnginePurpose::Interactive {
            // Kept until the engine is stopped, so what it said last can still be read once it is lost.
            self.generations.listening(ports.generation, Arc::clone(&ports.live));
            // Read here, off the UI thread; the models domain takes the copy.
            self.generations.registered(ports.generation, ports.registration.snapshot());
        }
        Ok(ports)
    }

    fn stop_instance(&self, handle: &EngineRuntimePorts, within_ms: u32) -> StopReport {
        self.generations.gone(handle.generation);
        self.activator.deactivate_engine(handle.instance, within_ms)
    }

    fn disconnect_instance(&self, handle: &EngineRuntimePorts) {
        self.generations.gone(handle.generation);
        self.activator.disconnect_engine(handle.instance);
    }
}

/// The engine generations handed out and what the interactive engine of the latest registered.
struct Generations {
    /// The generation of the next start.
    next: AtomicU64,
    interactive: Mutex<Option<(EngineGeneration, Result<EngineModelsSnapshot, CatalogError>)>>,
    /// The registry's instance each engine that was started and not stopped is.
    instances: Mutex<BTreeMap<EngineGeneration, Instance>>,
}

struct Instance {
    key: ResourceKey,
    generation: LeaseGeneration,
    /// It ended without being asked to.
    lost: bool,
    /// What an interactive engine reports. The runs of an automation engine are looked up instead.
    live: Option<Arc<dyn EngineLivePort>>,
}

impl Generations {
    fn next(&self) -> EngineGeneration {
        EngineGeneration::new(self.next.fetch_add(1, Ordering::SeqCst))
    }

    fn interactive(&self) -> MutexGuard<'_, Option<(EngineGeneration, Result<EngineModelsSnapshot, CatalogError>)>> {
        self.interactive.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn instances(&self) -> MutexGuard<'_, BTreeMap<EngineGeneration, Instance>> {
        self.instances.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn starting(&self, generation: EngineGeneration, context: &StartContext) {
        let instance = Instance { key: context.key.clone(), generation: context.generation, lost: false, live: None };
        self.instances().insert(generation, instance);
    }

    fn listening(&self, generation: EngineGeneration, live: Arc<dyn EngineLivePort>) {
        if let Some(instance) = self.instances().get_mut(&generation) {
            instance.live = Some(live);
        }
    }

    fn registered(&self, generation: EngineGeneration, facts: Result<EngineModelsSnapshot, CatalogError>) {
        // Held while writing, so an engine that is lost right now is not kept as the running one.
        let instances = self.instances();
        if instances.get(&generation).is_some_and(|instance| !instance.lost) {
            *self.interactive() = Some((generation, facts));
        }
    }

    fn gone(&self, generation: EngineGeneration) {
        self.instances().remove(&generation);
        self.interactive().take_if(|(held, _)| *held == generation);
    }
}

impl EngineLossWatcher for Generations {
    fn engine_lost(&self, generation: EngineGeneration) {
        let mut instances = self.instances();
        if let Some(instance) = instances.get_mut(&generation) {
            instance.lost = true;
            self.interactive().take_if(|(held, _)| *held == generation);
        }
    }
}

// ── the engine every domain port reaches ─────────────────────────────────────────────────────

/// A running engine held for one use; give it back with [`LazyEngine::give_back`].
#[derive(Debug)]
#[must_use]
pub struct HeldEngine {
    key: Arc<ResourceKey>,
    leased: Leased<EngineRuntimePorts>,
}

impl HeldEngine {
    pub const fn ports(&self) -> &EngineRuntimePorts {
        &self.leased.handle
    }

    pub const fn lease(&self) -> &ResourceLease {
        &self.leased.lease
    }
}

/// An engine held for work on another thread. Work that is refused or never runs gives it back too.
pub struct EngineHold {
    engine: Arc<LazyEngine>,
    held: Option<HeldEngine>,
}

impl EngineHold {
    pub const fn new(engine: Arc<LazyEngine>, held: HeldEngine) -> Self {
        Self { engine, held: Some(held) }
    }

    /// Sends `submission` once. See [`LazyEngine::send`].
    pub fn send(mut self, submission: &PromptSubmissionSnapshot) -> PromptReceipt {
        // The hold is full until it is sent on or dropped.
        self.held.take().map_or_else(PromptReceipt::unanswered, |held| self.engine.send(held, submission))
    }
}

impl Drop for EngineHold {
    fn drop(&mut self) {
        if let Some(held) = self.held.take() {
            self.engine.give_back(held);
        }
    }
}

/// A request that waits for the engine to become ready.
#[derive(Debug)]
#[must_use]
pub struct StartingEngine {
    key: Arc<ResourceKey>,
    waiter: WaiterId,
}

/// The immediate answer to a request for the engine.
#[derive(Debug)]
#[must_use]
pub enum EngineAnswer {
    Ready(HeldEngine),
    Starting(StartingEngine),
}

/// Where a request that waits for the engine stands.
#[derive(Debug)]
pub enum EnginePoll {
    Starting,
    Ready(HeldEngine),
    Failed(AcquireError),
}

/// The engine ports of the domains, over an engine that starts when one of them is first needed.
/// The blocking calls belong on a background lane.
pub struct LazyEngine {
    registry: HostResources,
    ids: Arc<dyn IdMintPort>,
    channel: BuildChannel,
    data_root: DataRootKey,
    owner: ServerOwner,
    account_epoch: AtomicU64,
    generations: Arc<Generations>,
    turns: Mutex<BTreeMap<SessionId, RunningTurn>>,
}

/// The engine a running turn keeps. Only an event of the same generation ends it.
struct RunningTurn {
    generation: EngineGeneration,
    held: HeldEngine,
}

impl std::fmt::Debug for LazyEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LazyEngine").field("registry", &self.registry).finish_non_exhaustive()
    }
}

/// What a request needs the engine for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineDemand {
    pub purpose: EnginePurpose,
    pub policy: ActivationPolicy,
    pub reason: ActivationReason,
    /// The capability asking, for the diagnostics.
    pub subject: &'static str,
}

impl EngineDemand {
    /// The user asked for something in a conversation.
    pub const fn user(subject: &'static str) -> Self {
        Self {
            purpose: EnginePurpose::Interactive,
            policy: ActivationPolicy::OnDemand,
            reason: ActivationReason::UserAction,
            subject,
        }
    }

    /// An automation run needs the engine of scheduled work.
    pub const fn automation(policy: ActivationPolicy, reason: ActivationReason) -> Self {
        Self { purpose: EnginePurpose::Automation, policy, reason, subject: "automation.run" }
    }
}

/// Where the engine runs and for whom, before its first start.
pub struct EngineSite {
    pub channel: BuildChannel,
    pub data_root: DataRootKey,
    pub account_epoch: AccountEpoch,
    /// The generation of the first start.
    pub generation: EngineGeneration,
}

impl LazyEngine {
    /// Registers `activator` as what starts engines. Starts nothing.
    pub fn new(
        activator: Arc<dyn EngineActivatorPort>,
        site: EngineSite,
        clock: Arc<dyn ClockPort>,
        ids: Arc<dyn IdMintPort>,
        diagnostics: Arc<RuntimeDiagnostics>,
    ) -> LazyEngine {
        let registry = ResourceRegistry::new(clock, Arc::clone(&ids), Arc::new(ThreadExecutor), diagnostics);
        let generations = Arc::new(Generations {
            next: AtomicU64::new(site.generation.get()),
            interactive: Mutex::new(None),
            instances: Mutex::new(BTreeMap::new()),
        });
        let owner = activator.engine_owner();
        activator.watch_losses(Arc::clone(&generations) as Arc<dyn EngineLossWatcher>);
        let driver = EngineDriver { activator, generations: Arc::clone(&generations) };
        registry.register_driver(ResourceKind::Engine, Arc::new(driver));
        LazyEngine {
            registry,
            ids,
            channel: site.channel,
            data_root: site.data_root,
            owner,
            account_epoch: AtomicU64::new(site.account_epoch.get()),
            generations,
            turns: Mutex::new(BTreeMap::new()),
        }
    }

    pub const fn registry(&self) -> &HostResources {
        &self.registry
    }

    fn turns(&self) -> MutexGuard<'_, BTreeMap<SessionId, RunningTurn>> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The key every request for `purpose` under the current account shares. The engine generation
    /// is not part of it: an engine is what has a generation, so asking for one cannot name it.
    pub fn key(&self, purpose: EnginePurpose) -> Result<ResourceKey, AcquireError> {
        let base = KeyBase {
            account_epoch: KeyPart::Known(AccountEpoch::new(self.account_epoch.load(Ordering::SeqCst))),
            purpose: KeyPart::Known(purpose),
            manager: self.owner.clone(),
            ..KeyBase::local(self.channel, self.data_root)
        };
        let projection = match purpose {
            EnginePurpose::Interactive => "interactive",
            EnginePurpose::Automation => "automation",
        };
        let scope = [(ScopeField::ServerId, "local"), (ScopeField::Projection, projection)];
        ResourceKey::new(ResourceKind::Engine, base, &scope)
            .map_err(|_| AcquireError::StartFailed(StartFailure::clean("engine-key-refused")))
    }

    fn activation(&self, demand: EngineDemand, scope: LifecycleScope) -> Result<ActivationRecord, AcquireError> {
        let refused = |code: &str| AcquireError::StartFailed(StartFailure::clean(code));
        let trigger = self.ids.mint_request_id().map_err(|_| refused("request-id-unavailable"))?;
        ActivationRecord::new(demand.policy, demand.reason, scope, trigger, demand.subject)
            .map_err(|_| refused("activation-not-admitted"))
    }

    /// Asking for the engine once the start restores its state is what L3 is; asking for it earlier
    /// stays visible as a start nobody intended.
    fn enter_on_demand(&self) {
        let diagnostics = self.registry.diagnostics();
        if diagnostics.phase() >= StartupPhase::L2 {
            diagnostics.enter_phase(StartupPhase::L3);
        }
    }

    /// Reports every engine that ended by itself as broken, so that the next request gets a new one
    /// instead. Nothing is started for that alone.
    fn settle_losses(&self) {
        let lost: Vec<(EngineGeneration, ResourceKey, LeaseGeneration)> = {
            let instances = self.generations.instances();
            let lost = instances.iter().filter(|(_, instance)| instance.lost);
            lost.map(|(engine, instance)| (*engine, instance.key.clone(), instance.generation)).collect()
        };
        for (engine, key, generation) in lost {
            // Refused while its start is still being settled and once a stop took it over.
            if self.registry.report_fault(&key, generation).is_err() {
                continue;
            }
            let ended: BTreeMap<SessionId, RunningTurn> = {
                let mut turns = self.turns();
                let (ended, kept) =
                    std::mem::take(&mut *turns).into_iter().partition(|(_, turn)| turn.generation == engine);
                *turns = kept;
                ended
            };
            ended.into_values().for_each(|turn| self.give_back(turn.held));
        }
    }

    /// Asks for the engine without waiting: it is ready, or it starts on another thread.
    pub fn request(&self, owner: LeaseOwner, demand: EngineDemand) -> Result<EngineAnswer, AcquireError> {
        self.enter_on_demand();
        self.settle_losses();
        let key = Arc::new(self.key(demand.purpose)?);
        let activation = self.activation(demand, crate::runtime::scope_of(&owner))?;
        let request =
            AcquireRequest { key: ResourceKey::clone(&key), owner, activation, wait_ms: ENGINE_START_WAIT_MS };
        Ok(match self.registry.acquire(request)? {
            Acquisition::Ready(leased) => EngineAnswer::Ready(HeldEngine { key, leased }),
            Acquisition::Waiting(waiter) => EngineAnswer::Starting(StartingEngine { key, waiter }),
        })
    }

    /// Where a waiting request stands, without waiting. An answer other than `Starting` is given
    /// once.
    pub fn poll(&self, starting: &StartingEngine) -> EnginePoll {
        match self.registry.poll(starting.waiter) {
            WaiterPoll::Pending => EnginePoll::Starting,
            WaiterPoll::Ready(leased) => EnginePoll::Ready(HeldEngine { key: Arc::clone(&starting.key), leased }),
            WaiterPoll::Failed(error) => EnginePoll::Failed(error),
        }
    }

    /// Waits for a request. Never on the UI thread.
    pub fn wait(&self, starting: &StartingEngine) -> Result<HeldEngine, AcquireError> {
        let leased = self.registry.wait(starting.waiter)?;
        Ok(HeldEngine { key: Arc::clone(&starting.key), leased })
    }

    /// Starts the engine without holding it: it is reclaimed when nobody asks for it in time.
    pub fn prewarm(&self, demand: EngineDemand) -> Result<(), AcquireError> {
        self.enter_on_demand();
        self.settle_losses();
        let key = self.key(demand.purpose)?;
        let activation = self.activation(demand, LifecycleScope::Application)?;
        self.registry.prewarm(key, &activation)
    }

    /// Gives up a waiting request. The start goes on only while someone else waits for it.
    pub fn cancel(&self, starting: &StartingEngine) {
        self.registry.cancel_waiter(starting.waiter);
    }

    /// Asks for the engine and waits for it. Never on the UI thread.
    pub fn request_blocking(&self, owner: LeaseOwner, demand: EngineDemand) -> Result<HeldEngine, AcquireError> {
        match self.request(owner, demand)? {
            EngineAnswer::Ready(held) => Ok(held),
            EngineAnswer::Starting(starting) => self.wait(&starting),
        }
    }

    /// Runs `call` on the engine `held` holds and gives it back. The engine is not reclaimed during
    /// the call, even when the window it was requested for closes meanwhile. An engine that stopped
    /// or that worked for an earlier account is not called at all.
    fn try_using<T>(&self, held: HeldEngine, call: impl FnOnce(&EngineRuntimePorts) -> T) -> Result<T, AcquireError> {
        // `account_changed` moves the epoch before it stops engines, so one of the two sees it.
        let current = KeyPart::Known(AccountEpoch::new(self.account_epoch.load(Ordering::SeqCst)));
        let in_flight = (held.key.base().account_epoch == current)
            .then(|| self.registry.occupy_under(&held.key, &held.leased.lease, IdleBlocker::InFlight))
            .flatten();
        let answer = in_flight.map(|_in_flight| call(&held.leased.handle)).ok_or(AcquireError::Invalidated);
        self.give_back(held);
        answer
    }

    /// Runs `call` on the engine, starting it if needed.
    fn with_engine<T>(
        &self,
        demand: EngineDemand,
        call: impl FnOnce(&EngineRuntimePorts) -> T,
    ) -> Result<T, AcquireError> {
        let held = self.request_blocking(LeaseOwner::Application, demand)?;
        self.try_using(held, call)
    }

    /// Sends `submission` once on the engine `held` holds. An admitted prompt keeps the engine for
    /// its turn. Nothing is sent to an engine that is no longer the current one, and the receipt
    /// then says that no answer came.
    pub fn send(&self, held: HeldEngine, submission: &PromptSubmissionSnapshot) -> PromptReceipt {
        self.try_using(held, |engine| {
            // Held before the prompt is sent: an engine may report the end of a short turn before it
            // answers the prompt that started it.
            let session = submission.session_id.as_ref();
            let turn = session.filter(|session| self.turn_started_in(session, engine.generation));
            let receipt = send_prepared(engine.prompts.as_ref(), submission);
            let admitted =
                receipt.admission == PromptAdmission::Admitted || receipt.probed == Some(ReconcileOutcome::Accepted);
            if let (false, Some(session)) = (admitted, turn) {
                self.turn_ended_in(session, engine.generation);
            }
            receipt
        })
        .unwrap_or_else(|_| PromptReceipt::unanswered())
    }

    /// Returns an engine nothing needs any more. One that stopped meanwhile took its leases along.
    pub fn give_back(&self, held: HeldEngine) {
        self.registry.release(&held.key, &held.leased.lease).ok();
    }

    /// Whether an engine for `purpose` runs now.
    pub fn is_running(&self, purpose: EnginePurpose) -> bool {
        self.key(purpose)
            .ok()
            .and_then(|key| self.registry.view(&key))
            .is_some_and(|view| view.state() == RuntimeState::Ready)
    }

    /// Holds the engine of `generation` if it is the one that runs. Never starts one.
    fn join(&self, generation: EngineGeneration, owner: LeaseOwner, demand: EngineDemand) -> Option<HeldEngine> {
        let (key, instance) = {
            let instances = self.generations.instances();
            let running = instances.get(&generation).filter(|instance| !instance.lost)?;
            (Arc::new(running.key.clone()), running.generation)
        };
        let activation = self.activation(demand, crate::runtime::scope_of(&owner)).ok()?;
        let leased = self.registry.join_ready(&key, instance, owner, &activation)?;
        Some(HeldEngine { key, leased })
    }

    /// What the interactive engine of `generation` reported since the last call, oldest first and at
    /// most `limit` at once. Nothing comes from an engine of an earlier account.
    pub fn notifications(&self, generation: EngineGeneration, limit: usize) -> Vec<EngineLiveNotification> {
        let current = KeyPart::Known(AccountEpoch::new(self.account_epoch.load(Ordering::SeqCst)));
        let live = {
            let instances = self.generations.instances();
            let of_account = |instance: &&Instance| instance.key.base().account_epoch == current;
            instances.get(&generation).filter(of_account).and_then(|instance| instance.live.clone())
        };
        live.map_or_else(Vec::new, |live| std::iter::from_fn(|| live.next_notification()).take(limit).collect())
    }

    /// Reads what the engine of `generation` holds of `session`; `None` once that engine is gone.
    /// Never on the UI thread.
    pub fn read_session(&self, session: &SessionId, generation: EngineGeneration) -> Option<SessionRead> {
        let demand = EngineDemand {
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::Recovery,
            ..EngineDemand::user("conversation.recover")
        };
        let held = self.join(generation, LeaseOwner::Session { id: session.clone() }, demand)?;
        let read = |engine: &EngineRuntimePorts| SessionRead {
            history: engine.live.history(session),
            approvals: engine.live.pending_approvals(session),
        };
        self.try_using(held, read).ok()
    }

    /// Reads again what the engine of `generation` registered. Never on the UI thread.
    pub fn refresh_registration(&self, generation: EngineGeneration) {
        let demand = EngineDemand {
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::CapabilityDiscovery,
            ..EngineDemand::user("models.refresh")
        };
        let Some(held) = self.join(generation, LeaseOwner::Application, demand) else { return };
        self.try_using(held, |engine| self.generations.registered(generation, engine.registration.snapshot())).ok();
    }

    /// A turn of `session` runs on the engine of `generation`: it is not reclaimed until the turn
    /// ends. A turn is never a reason to start an engine, and one on a later engine takes the place
    /// of what an earlier engine left. Returns whether the turn was not known before.
    pub fn turn_started_in(&self, session: &SessionId, generation: EngineGeneration) -> bool {
        // Held while the lease is taken, so an account change ends this turn like every other one.
        let mut turns = self.turns();
        if turns.get(session).is_some_and(|turn| turn.generation >= generation) {
            return false;
        }
        let owner = LeaseOwner::Session { id: session.clone() };
        let Some(held) = self.join(generation, owner, EngineDemand::user("running-turn")) else { return false };
        if let Some(earlier) = turns.insert(session.clone(), RunningTurn { generation, held }) {
            self.give_back(earlier.held);
        }
        true
    }

    /// The turn of `session` on the engine of `generation` ended; the engine is reclaimed once
    /// nothing else holds it. A turn on another engine goes on.
    pub fn turn_ended_in(&self, session: &SessionId, generation: EngineGeneration) {
        let ended = {
            let mut turns = self.turns();
            let current = turns.get(session).is_some_and(|turn| turn.generation == generation);
            current.then(|| turns.remove(session)).flatten()
        };
        if let Some(ended) = ended {
            self.give_back(ended.held);
        }
    }

    /// The work of `session` is over, whichever engine it ran on.
    pub fn work_settled(&self, session: &SessionId) {
        let ended = self.turns().remove(session);
        if let Some(ended) = ended {
            self.give_back(ended.held);
        }
    }

    /// Sessions whose turn holds an engine now.
    pub fn running_turns(&self) -> Vec<SessionId> {
        self.turns().keys().cloned().collect()
    }

    /// The account changed: engines of the earlier one stop and requests made under it end.
    pub fn account_changed(&self, epoch: AccountEpoch) {
        self.account_epoch.store(epoch.get(), Ordering::SeqCst);
        self.registry.invalidate(&FenceChange::Account(epoch));
        self.turns().clear();
    }

    /// An engine adapter reported `generation`; later starts get later ones.
    pub fn generation_seen(&self, generation: EngineGeneration) {
        self.generations.next.fetch_max(generation.get().saturating_add(1), Ordering::SeqCst);
    }

    /// The models and tools the running interactive engine registered.
    pub fn registration(&self) -> Option<Result<EngineModelsSnapshot, CatalogError>> {
        self.generations.interactive().as_ref().map(|(_, facts)| facts.clone())
    }

    /// The generation of the interactive engine that runs now.
    pub fn running_generation(&self) -> Option<EngineGeneration> {
        self.generations.interactive().as_ref().map(|(generation, _)| *generation)
    }

    /// The engine port of automation runs that start for `reason`.
    pub fn automation(self: &Arc<Self>, policy: ActivationPolicy, reason: ActivationReason) -> LazyAutomation {
        LazyAutomation { engine: Arc::clone(self), policy, reason }
    }
}

/// Nothing is known to have been sent or not: the receipt is looked up by its id, never resent.
fn unanswered<E>() -> MutationFailure<E> {
    MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport }
}

impl PromptTransportPort for LazyEngine {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        let demand = EngineDemand::user("conversation.send");
        self.with_engine(demand, |engine| engine.prompts.submit(submission))
            .unwrap_or_else(|_| PromptAdmission::Rejected { failure: unanswered() })
    }
}

impl PromptReconcilePort for LazyEngine {
    fn probe_admitted(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome {
        let demand = EngineDemand::user("conversation.send");
        self.with_engine(demand, |engine| engine.prompts.probe_admitted(session, message))
            .unwrap_or(ReconcileOutcome::StillUnknown)
    }
}

impl EngineControlPort for LazyEngine {
    /// A transcript of an attached file starts the engine. Everything else addresses work of an
    /// engine that already runs: with none running there is nothing to stop or steer, and none is
    /// started for it.
    fn control(&self, request: &EngineControl) -> Result<(), ControlFailure> {
        let ask = |engine: &EngineRuntimePorts| engine.control.control(request);
        let answer = match request {
            EngineControl::StartTranscript { .. } => {
                let demand = EngineDemand {
                    policy: ActivationPolicy::OnEvent,
                    reason: ActivationReason::Attachment,
                    ..EngineDemand::user("conversation.attachment")
                };
                self.with_engine(demand, ask).ok()
            }
            EngineControl::Interrupt { .. }
            | EngineControl::SetDelivery { .. }
            | EngineControl::CancelQueued { .. }
            | EngineControl::CancelTranscript { .. } => {
                let demand = EngineDemand::user("conversation.control");
                self.running_generation()
                    .and_then(|generation| self.join(generation, LeaseOwner::Application, demand))
                    .and_then(|held| self.try_using(held, ask).ok())
            }
        };
        answer.unwrap_or(Err(ControlFailure::EngineOffline))
    }
}

impl LazyEngine {
    fn reply(
        &self,
        reply: impl FnOnce(&dyn ApprovalReplyPort) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>>,
    ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
        let demand = EngineDemand::user("conversation.approval");
        self.with_engine(demand, |engine| reply(engine.approvals.as_ref())).unwrap_or_else(|_| Err(unanswered()))
    }
}

impl ApprovalReplyPort for LazyEngine {
    fn reply_once(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
        self.reply(|port| port.reply_once(request, fence))
    }

    fn reply_reject(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
        self.reply(|port| port.reply_reject(request, fence))
    }
}

/// The registrations of the engine that runs, else those of its last run as `at_rest` reads them.
/// Reading them never starts an engine and never waits for one.
pub struct LazyRegistration {
    engine: Arc<LazyEngine>,
    at_rest: Box<dyn RegistrationSource>,
}

impl LazyRegistration {
    pub fn new(engine: Arc<LazyEngine>, at_rest: Box<dyn RegistrationSource>) -> Self {
        Self { engine, at_rest }
    }
}

impl RegistrationSource for LazyRegistration {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        self.engine.registration().unwrap_or_else(|| self.at_rest.snapshot())
    }
}

/// The engine of automation runs. A run keeps it until the run is settled.
pub struct LazyAutomation {
    engine: Arc<LazyEngine>,
    policy: ActivationPolicy,
    reason: ActivationReason,
}

impl LazyAutomation {
    fn call<T>(
        &self,
        policy: ActivationPolicy,
        reason: ActivationReason,
        call: impl FnOnce(&EngineRuntimePorts) -> T,
    ) -> Result<T, AcquireError> {
        self.engine.with_engine(EngineDemand::automation(policy, reason), call)
    }
}

impl AutomationEnginePort for LazyAutomation {
    fn stage(&self, request: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
        self.call(self.policy, self.reason, |engine| {
            let staged = engine.automation.stage(request);
            if !matches!(staged, Err(MutationFailure::Definite { .. })) {
                self.engine.turn_started_in(&request.staged.session_id, engine.generation);
            }
            staged
        })
        .unwrap_or_else(|_| Err(unanswered()))
    }

    fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        self.call(self.policy, self.reason, |engine| {
            let steered = engine.automation.steer(staged);
            if steered.is_ok() {
                self.engine.turn_started_in(&staged.session_id, engine.generation);
            }
            steered
        })
        .unwrap_or_else(|_| Err(unanswered()))
    }

    fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        let cancelled = self.call(self.policy, self.reason, |engine| engine.automation.cancel(staged));
        let cancelled = cancelled.unwrap_or_else(|_| Err(unanswered()));
        if cancelled.is_ok() {
            self.engine.work_settled(&staged.session_id);
        }
        cancelled
    }

    /// A run left unfinished is looked up on the engine that holds it, so this is a recovery.
    fn probe(&self, staged: &StagedPromptRef) -> StagedProbe {
        self.call(ActivationPolicy::OnEvent, ActivationReason::Recovery, |engine| engine.automation.probe(staged))
            .unwrap_or(StagedProbe::Unreachable { cause: AmbiguousCause::Transport })
    }
}
