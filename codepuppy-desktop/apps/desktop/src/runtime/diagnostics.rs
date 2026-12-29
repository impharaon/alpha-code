//! Redacted runtime diagnostics and the per-run invariants (ADR-059, design §4.9 RT-12, RT-15,
//! `runtime-benchmarks.json`).
//!
//! What is kept: counters, the closed names of the runtime contract, request ids and labels reduced
//! by [`DiagnosticLabel`]. What never enters: message text, credentials, absolute paths, endpoints
//! and attachment content. An event that did not happen stays `None`; it is never reported as zero.
//!
//! What is worth reading after the run is written into the log of this application besides
//! ([`RuntimeDiagnostics::write_to`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::ThreadId;

use codepuppy_contracts::entities::{EngineGeneration, RequestId};
use codepuppy_contracts::ports::{IdMintPort, MonotonicInstant};
use codepuppy_contracts::runtime::{
    ActivationReason, ActivationRecord, RuntimeEvent, RuntimeState, StartupPhase, TransitionGuard,
};
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_engine::sidecar_wire::{PermissionStep, UnmaskedSecret};
use codepuppy_platform::system::log_files::{LogPort, Record};
use codepuppy_ui::{DiagnosticLabel, StartupTimeline};

use super::resource_registry::{AcquireError, ResourceKind};
use super::task_supervisor::{LaneGauge, LaneLoad};

/// Reasons whose activations are counted on their own, apart from what the user's current action
/// needed (`runtime-benchmarks.json` `separateReasons`, RX-01).
pub const SEPARATE_REASONS: [ActivationReason; 9] = [
    ActivationReason::CapabilityDiscovery,
    ActivationReason::RequiredHook,
    ActivationReason::Subscription,
    ActivationReason::ExplicitConnect,
    ActivationReason::AuthorizationCheck,
    ActivationReason::HealthCheck,
    ActivationReason::Recovery,
    ActivationReason::Prewarm,
    ActivationReason::ScheduledTask,
];

/// Entries kept of each unbounded kind; the oldest go first. Counters are never dropped.
const KEPT: usize = 512;

/// Why an instance began to stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StopReason {
    Idle,
    /// Everyone who wanted it withdrew before it was ready.
    NoDemand,
    /// The identity it was started under changed.
    Fenced,
    Fault,
    /// A degraded instance is stopped before it is replaced.
    Drained,
    Shutdown,
}

/// One request correlated across activation, waiting and release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CorrelationSpan {
    pub request_id: RequestId,
    pub kind: ResourceKind,
    pub wait_ms: Option<u64>,
    /// Whether the resource was already there.
    pub cache_hit: Option<bool>,
    pub lease_count: usize,
    pub stop_reason: Option<StopReason>,
    pub error_code: Option<DiagnosticLabel>,
}

impl CorrelationSpan {
    pub(super) fn acquired(
        kind: ResourceKind,
        activation: &ActivationRecord,
        wait_ms: u64,
        hit: bool,
        lease_count: usize,
    ) -> Self {
        Self {
            request_id: activation.trigger_id.clone(),
            kind,
            wait_ms: Some(wait_ms),
            cache_hit: Some(hit),
            lease_count,
            stop_reason: None,
            error_code: None,
        }
    }

    pub(super) fn refused(kind: ResourceKind, activation: &ActivationRecord, error: &AcquireError) -> Self {
        Self {
            request_id: activation.trigger_id.clone(),
            kind,
            wait_ms: None,
            cache_hit: None,
            lease_count: 0,
            stop_reason: None,
            error_code: Some(error.code()),
        }
    }
}

/// One activation, the startup phase it fell into and the category it started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivationEntry {
    pub phase: StartupPhase,
    /// `None` for a service that is not a registry resource (a recovery pass, a scheduler).
    pub kind: Option<ResourceKind>,
    pub record: ActivationRecord,
}

impl ActivationEntry {
    /// Whether the activation is one of the separately counted exceptions.
    pub fn is_separate(&self) -> bool {
        SEPARATE_REASONS.contains(&self.record.reason)
    }

    /// Whether an optional resource started before anyone asked for it: during L0 to L2, for a
    /// category that only a trigger may start, and for none of the separately counted reasons.
    pub fn is_unintended(&self) -> bool {
        let optional = self.kind.is_some_and(|kind| {
            matches!(
                kind,
                ResourceKind::Engine
                    | ResourceKind::Model
                    | ResourceKind::Plugin
                    | ResourceKind::Service
                    | ResourceKind::Connection
                    | ResourceKind::Container
                    | ResourceKind::Document
                    | ResourceKind::Job
                    | ResourceKind::Page
                    | ResourceKind::Terminal
            )
        });
        optional && self.phase <= StartupPhase::L2 && !self.is_separate()
    }
}

/// One listed step of the state machine as it was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TransitionName {
    pub from: &'static str,
    pub event: &'static str,
    pub to: &'static str,
    pub guard: &'static str,
}

#[derive(Default)]
struct Entries {
    phase: Option<StartupPhase>,
    activations: VecDeque<ActivationEntry>,
    unintended: u64,
    separate: BTreeMap<ActivationReason, u64>,
    spans: VecDeque<CorrelationSpan>,
    transitions: BTreeSet<TransitionName>,
    stops: BTreeMap<StopReason, u64>,
    milestones: BTreeMap<StartupMilestone, MonotonicInstant>,
    lanes: BTreeMap<&'static str, Arc<LaneGauge>>,
    engine_permissions: VecDeque<EnginePermission>,
    unmasked: VecDeque<UnmaskedSecret>,
}

/// One model step as the engine of `generation` told of it.
struct EnginePermission {
    generation: EngineGeneration,
    step: PermissionStep,
    /// It was told of again, and differently: neither is taken for what happened.
    contested: bool,
}

/// The part of the log this application writes itself.
pub const APPLICATION_LOG: &str = "main";
/// The part with what an engine prints.
pub const ENGINE_LOG: &str = "server";

/// The runtime's diagnostics. Shared by the registry and the host.
#[derive(Default)]
pub struct RuntimeDiagnostics {
    entries: Mutex<Entries>,
    frame: FrameThreadWatch,
    log: OnceLock<Arc<dyn LogPort>>,
    /// Of the last failure on the thread that draws.
    failure: Mutex<Option<Arc<Record>>>,
}

fn keep<T>(entries: &mut VecDeque<T>, entry: T) {
    if entries.len() >= KEPT {
        entries.pop_front();
    }
    entries.push_back(entry);
}

impl RuntimeDiagnostics {
    fn lock(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What happens from now on is written into `log`, too, which begins with the first window. There is one for
    /// the whole run.
    pub fn write_to(&self, log: Arc<dyn LogPort>) {
        self.log.set(log).ok();
    }

    /// The log of this run, if there is one.
    pub fn log(&self) -> Option<&Arc<dyn LogPort>> {
        self.log.get()
    }

    /// Writes what `text` gives into the log of this application. It names what happened and never what the user
    /// wrote.
    pub fn note(&self, text: impl FnOnce() -> String) {
        if let Some(log) = self.log.get() {
            log.write(APPLICATION_LOG, &text());
        }
    }

    /// What writes down what it is given as [`Self::note`] does, under a number of `ids` that whoever sees it can tell us.
    pub fn refers(self: &Arc<Self>, ids: &Arc<dyn IdMintPort>) -> Box<dyn Fn(&str) -> String> {
        let (own, ids) = (Arc::clone(self), Arc::clone(ids));
        Box::new(move |what| {
            let number = ids.mint_request_id().map(|id| id.as_str().to_owned()).unwrap_or_default();
            own.note(|| format!("{what} ({number})"));
            number
        })
    }

    /// Writes down that something failed on this thread, as [`Self::note`] does. On the thread that draws it may be a
    /// page, which says what became of the [record](Self::take_failure).
    pub fn failed(&self, text: &str) {
        let Some(log) = self.log.get() else { return };
        if self.frame.on_frame_thread() {
            *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(log.keep(APPLICATION_LOG, text));
        } else {
            log.write(APPLICATION_LOG, text);
        }
    }

    /// What was written down of the failure the thread that draws has just come out of.
    pub fn take_failure(&self) -> Option<Arc<Record>> {
        self.failure.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    /// An engine printed `line`.
    pub fn engine_printed(&self, generation: EngineGeneration, line: &str) {
        if let Some(log) = self.log.get() {
            log.write(ENGINE_LOG, &format!("g{} {line}", generation.get()));
        }
    }

    /// Does `work`, which empties the folder of the log, while nothing is written there.
    pub fn while_nothing_is_written<T>(&self, work: impl FnOnce() -> T) -> T {
        let log = self.log.get();
        log.inspect(|log| log.hold());
        let done = work();
        log.inspect(|log| log.go_on());
        done
    }

    /// The process reached `phase`. Phases only advance.
    pub fn enter_phase(&self, phase: StartupPhase) {
        let is_later = {
            let mut entries = self.lock();
            let is_later = Some(phase) > entries.phase;
            entries.phase = entries.phase.max(Some(phase));
            is_later
        };
        if is_later {
            self.note(|| format!("start: {phase:?}"));
            if phase > StartupPhase::L0 {
                self.log.get().inspect(|log| log.begin());
            }
        }
    }

    /// The latest phase reached; [`StartupPhase::L0`] until something says otherwise.
    pub fn phase(&self) -> StartupPhase {
        self.lock().phase.unwrap_or(StartupPhase::L0)
    }

    /// `milestone` was reached `at` that instant, on whichever thread. Only the first time counts.
    pub fn reach(&self, milestone: StartupMilestone, at: MonotonicInstant) {
        self.lock().milestones.entry(milestone).or_insert(at);
    }

    /// The milestones reached away from the frame, each with its first instant.
    pub fn milestones(&self) -> BTreeMap<StartupMilestone, MonotonicInstant> {
        self.lock().milestones.clone()
    }

    /// Counts the background lane called `name` from now on.
    pub fn watch_lane(&self, name: &'static str, gauge: Arc<LaneGauge>) {
        self.lock().lanes.insert(name, gauge);
    }

    /// Where the work of every background lane is now, by the name of the lane.
    pub fn lane_loads(&self) -> BTreeMap<&'static str, LaneLoad> {
        self.lock().lanes.iter().map(|(name, gauge)| (*name, gauge.load())).collect()
    }

    /// The engine of `generation` told of a model step. The same said twice is one step; one step under two
    /// requests, or two under one, is a contradiction.
    pub fn record_engine_permission(&self, generation: EngineGeneration, step: PermissionStep) {
        let told = &mut self.lock().engine_permissions;
        let same = |one: &PermissionStep| one.request_id == step.request_id || one.step_id == step.step_id;
        match told.iter_mut().find(|one| one.generation == generation && same(&one.step)) {
            None => keep(told, EnginePermission { generation, step, contested: false }),
            Some(known) => known.contested |= known.step != step,
        }
    }

    /// What the engines measured of each model step, oldest first (`enginePermission` in
    /// `runtime-benchmarks.json`). Empty while no engine told of one, and without the contested ones: a step
    /// that was not measured is never one that took no time.
    pub fn engine_permissions(&self) -> Vec<(EngineGeneration, PermissionStep)> {
        let entries = self.lock();
        let sound = entries.engine_permissions.iter().filter(|one| !one.contested);
        sound.map(|one| (one.generation, one.step.clone())).collect()
    }

    /// How many model steps were told of in two ways.
    pub fn contested_engine_permissions(&self) -> usize {
        self.lock().engine_permissions.iter().filter(|one| one.contested).count()
    }

    /// An engine says that it could not mask the secrets of something it was about to show.
    pub fn record_unmasked(&self, told: UnmaskedSecret) {
        keep(&mut self.lock().unmasked, told);
    }

    /// Each of those the engines told of, the oldest first.
    pub fn unmasked(&self) -> Vec<UnmaskedSecret> {
        self.lock().unmasked.iter().cloned().collect()
    }

    /// What they told of goes with the data it was about.
    pub fn forget_unmasked(&self) {
        self.lock().unmasked.clear();
    }

    /// Records one start of a registry resource.
    pub fn record_activation(&self, kind: ResourceKind, record: ActivationRecord) {
        self.push_activation(Some(kind), record);
    }

    /// Records one start of a service that is no registry resource.
    pub fn record_service(&self, record: ActivationRecord) {
        self.push_activation(None, record);
    }

    fn push_activation(&self, kind: Option<ResourceKind>, record: ActivationRecord) {
        self.note(|| {
            let what = kind.map_or_else(|| String::from("service"), |kind| format!("{kind:?}"));
            let ActivationRecord { reason, subject, trigger_id, .. } = &record;
            format!("{what} starts for {subject}: {reason:?} ({})", trigger_id.as_str())
        });
        let mut entries = self.lock();
        let phase = entries.phase.unwrap_or(StartupPhase::L0);
        let entry = ActivationEntry { phase, kind, record };
        if entry.is_separate() {
            let count = entries.separate.entry(entry.record.reason).or_insert(0);
            *count = count.saturating_add(1);
        }
        if entry.is_unintended() {
            entries.unintended = entries.unintended.saturating_add(1);
        }
        keep(&mut entries.activations, entry);
    }

    pub fn activations(&self) -> Vec<ActivationEntry> {
        self.lock().activations.iter().cloned().collect()
    }

    /// Activations of the separately counted reasons, by reason.
    pub fn separate_activations(&self) -> BTreeMap<ActivationReason, u64> {
        self.lock().separate.clone()
    }

    /// Optional resources that started during L0 to L2 without a separately counted reason.
    pub fn unintended_activations(&self) -> u64 {
        self.lock().unintended
    }

    pub fn record_span(&self, span: CorrelationSpan) {
        if let Some(error) = &span.error_code {
            self.note(|| format!("{:?} refused: {} ({})", span.kind, error.as_str(), span.request_id.as_str()));
        }
        keep(&mut self.lock().spans, span);
    }

    pub fn spans(&self) -> Vec<CorrelationSpan> {
        self.lock().spans.iter().cloned().collect()
    }

    /// The spans of one request, oldest first.
    pub fn spans_of(&self, request: &RequestId) -> Vec<CorrelationSpan> {
        self.lock().spans.iter().filter(|span| &span.request_id == request).cloned().collect()
    }

    pub(super) fn record_transition(
        &self,
        from: RuntimeState,
        event: RuntimeEvent,
        to: RuntimeState,
        guard: TransitionGuard,
    ) {
        let name = TransitionName { from: from.name(), event: event.name(), to: to.name(), guard: guard.name() };
        self.lock().transitions.insert(name);
    }

    /// Every listed step taken so far, once each.
    pub fn transitions(&self) -> BTreeSet<TransitionName> {
        self.lock().transitions.clone()
    }

    pub(super) fn record_stop(&self, reason: StopReason) {
        self.note(|| format!("a resource stops: {reason:?}"));
        let mut entries = self.lock();
        let count = entries.stops.entry(reason).or_insert(0);
        *count = count.saturating_add(1);
    }

    /// How often instances began to stop, by reason.
    pub fn stops(&self) -> BTreeMap<StopReason, u64> {
        self.lock().stops.clone()
    }

    /// Watches what the frame thread does.
    pub const fn frame(&self) -> &FrameThreadWatch {
        &self.frame
    }
}

/// Counts network and blocking system calls made on the thread that draws frames. Production
/// adapters report each call here from the thread that makes it, so the count is observed, not
/// assumed.
#[derive(Debug, Default)]
pub struct FrameThreadWatch {
    frame_thread: OnceLock<ThreadId>,
    sync_network: AtomicU64,
    blocking_io: AtomicU64,
}

impl FrameThreadWatch {
    /// The calling thread draws the frames from now on. The first caller wins.
    pub fn watch_current_thread(&self) {
        self.frame_thread.get_or_init(|| std::thread::current().id());
    }

    fn on_frame_thread(&self) -> bool {
        self.frame_thread.get().is_some_and(|thread| *thread == std::thread::current().id())
    }

    /// A network request is about to run on the calling thread.
    pub fn note_network(&self) {
        if self.on_frame_thread() {
            self.sync_network.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// A blocking system call (key store, browser hand-over, stored file, folder lookup) is about
    /// to run on the calling thread.
    pub fn note_blocking(&self) {
        if self.on_frame_thread() {
            self.blocking_io.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub fn sync_network(&self) -> u64 {
        self.sync_network.load(Ordering::SeqCst)
    }

    pub fn blocking_io(&self) -> u64 {
        self.blocking_io.load(Ordering::SeqCst)
    }
}

/// How long after process entry each milestone was reached, in milliseconds. A milestone that was
/// not reached is `None`.
pub fn startup_report(timeline: &StartupTimeline) -> [(StartupMilestone, Option<u64>); 6] {
    StartupMilestone::ALL.map(|milestone| (milestone, timeline.elapsed_nanos(milestone).map(|nanos| nanos / 1_000_000)))
}

// ── per-run invariants ───────────────────────────────────────────────────────────────────────

/// The thirteen counts that must be zero in every run (`runtime-benchmarks.json` `zeroPerRun`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ZeroPerRun {
    UnusedPluginBlockingLoads,
    UnusedPluginProcesses,
    UnusedConnections,
    UnusedOfficeProcesses,
    UnusedMediaProcesses,
    UnusedDockerProcesses,
    DuplicateSharedStarts,
    DuplicateSharedConnections,
    FullManifestScansPerSend,
    UiSyncNetwork,
    UiBlockingIo,
    IdleAuthorizationLoss,
    OwnedChildrenAfterExit,
}

impl ZeroPerRun {
    pub const ALL: [ZeroPerRun; 13] = [
        ZeroPerRun::UnusedPluginBlockingLoads,
        ZeroPerRun::UnusedPluginProcesses,
        ZeroPerRun::UnusedConnections,
        ZeroPerRun::UnusedOfficeProcesses,
        ZeroPerRun::UnusedMediaProcesses,
        ZeroPerRun::UnusedDockerProcesses,
        ZeroPerRun::DuplicateSharedStarts,
        ZeroPerRun::DuplicateSharedConnections,
        ZeroPerRun::FullManifestScansPerSend,
        ZeroPerRun::UiSyncNetwork,
        ZeroPerRun::UiBlockingIo,
        ZeroPerRun::IdleAuthorizationLoss,
        ZeroPerRun::OwnedChildrenAfterExit,
    ];

    /// The invariant's name in `runtime-benchmarks.json`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::UnusedPluginBlockingLoads => "unusedPluginBlockingLoads",
            Self::UnusedPluginProcesses => "unusedPluginProcesses",
            Self::UnusedConnections => "unusedConnections",
            Self::UnusedOfficeProcesses => "unusedOfficeProcesses",
            Self::UnusedMediaProcesses => "unusedMediaProcesses",
            Self::UnusedDockerProcesses => "unusedDockerProcesses",
            Self::DuplicateSharedStarts => "duplicateSharedStarts",
            Self::DuplicateSharedConnections => "duplicateSharedConnections",
            Self::FullManifestScansPerSend => "fullManifestScansPerSend",
            Self::UiSyncNetwork => "uiSyncNetwork",
            Self::UiBlockingIo => "uiBlockingIO",
            Self::IdleAuthorizationLoss => "idleAuthorizationLoss",
            Self::OwnedChildrenAfterExit => "ownedChildrenAfterExit",
        }
    }
}

/// What one run counted for each invariant. A count nobody took is missing, and a missing count
/// fails the check: an unmeasured invariant is not a kept one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeInvariantReport {
    counts: BTreeMap<ZeroPerRun, u64>,
}

/// The invariants a run broke or did not measure.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the run broke [{}] and did not measure [{}]", names(broken), names(unmeasured))]
pub struct InvariantViolation {
    pub broken: Vec<ZeroPerRun>,
    pub unmeasured: Vec<ZeroPerRun>,
}

fn names(invariants: &[ZeroPerRun]) -> String {
    invariants.iter().map(|invariant| invariant.name()).collect::<Vec<_>>().join(", ")
}

impl RuntimeInvariantReport {
    /// Records what the run counted for `invariant`; counting it again adds up.
    #[must_use]
    pub fn count(mut self, invariant: ZeroPerRun, observed: u64) -> Self {
        let count = self.counts.entry(invariant).or_insert(0);
        *count = count.saturating_add(observed);
        self
    }

    pub fn observed(&self, invariant: ZeroPerRun) -> Option<u64> {
        self.counts.get(&invariant).copied()
    }

    /// Whether every invariant was measured and is zero; the error names each one that is not.
    pub fn verify(&self) -> Result<(), InvariantViolation> {
        let broken: Vec<ZeroPerRun> =
            ZeroPerRun::ALL.into_iter().filter(|invariant| self.observed(*invariant).is_some_and(|n| n > 0)).collect();
        let unmeasured: Vec<ZeroPerRun> =
            ZeroPerRun::ALL.into_iter().filter(|invariant| self.observed(*invariant).is_none()).collect();
        if broken.is_empty() && unmeasured.is_empty() { Ok(()) } else { Err(InvariantViolation { broken, unmeasured }) }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::ports::MonotonicInstant;
    use codepuppy_contracts::runtime::{ActivationPolicy, LifecycleScope};
    use codepuppy_engine::sidecar_wire::{PermissionCache, PermissionOutcome};

    use super::*;

    fn record(policy: ActivationPolicy, reason: ActivationReason) -> ActivationRecord {
        let trigger = RequestId::new("req-diagnostics").unwrap();
        ActivationRecord::new(policy, reason, LifecycleScope::Application, trigger, "component").unwrap()
    }

    #[test]
    fn exceptions_are_counted_apart_from_unintended_starts() {
        let diagnostics = RuntimeDiagnostics::default();
        diagnostics.enter_phase(StartupPhase::L2);
        diagnostics.record_activation(
            ResourceKind::Service,
            record(ActivationPolicy::OnEvent, ActivationReason::CapabilityDiscovery),
        );
        assert_eq!(diagnostics.unintended_activations(), 0, "a named discovery is an exception, not a leak");
        assert_eq!(diagnostics.separate_activations().get(&ActivationReason::CapabilityDiscovery), Some(&1));
        diagnostics.record_activation(
            ResourceKind::Connection,
            record(ActivationPolicy::AfterFirstFrame, ActivationReason::FirstFrameReady),
        );
        assert_eq!(diagnostics.unintended_activations(), 1, "the first frame is no reason to connect");
        diagnostics.enter_phase(StartupPhase::L3);
        diagnostics
            .record_activation(ResourceKind::Engine, record(ActivationPolicy::OnDemand, ActivationReason::UserAction));
        assert_eq!(diagnostics.unintended_activations(), 1, "the user's own action starts what it needs");
        diagnostics.enter_phase(StartupPhase::L1);
        assert_eq!(diagnostics.phase(), StartupPhase::L3, "phases do not go back");
    }

    #[test]
    fn unreached_milestones_stay_unset() {
        let mut timeline = StartupTimeline::start(MonotonicInstant::from_nanos(0));
        timeline.mark(StartupMilestone::FirstFrame, MonotonicInstant::from_nanos(3_000_000), None).unwrap();
        let report = startup_report(&timeline);
        let at = |milestone| report.iter().find(|(name, _)| *name == milestone).unwrap().1;
        assert_eq!(at(StartupMilestone::ProcessEntry), Some(0));
        assert_eq!(at(StartupMilestone::FirstFrame), Some(3));
        assert_eq!(at(StartupMilestone::EngineHttpReady), None, "never zero for something that did not happen");
        assert_eq!(at(StartupMilestone::FirstMessageAdmitted), None);
    }

    #[test]
    fn only_calls_on_the_frame_thread_count_against_it() {
        let watch = FrameThreadWatch::default();
        watch.note_network();
        assert_eq!(watch.sync_network(), 0, "no thread draws frames yet");
        watch.watch_current_thread();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                watch.note_network();
                watch.note_blocking();
            });
        });
        assert_eq!((watch.sync_network(), watch.blocking_io()), (0, 0));
        watch.note_network();
        watch.note_blocking();
        assert_eq!((watch.sync_network(), watch.blocking_io()), (1, 1));
    }

    #[test]
    fn a_report_holds_only_when_every_invariant_was_measured_as_zero() {
        let clean = ZeroPerRun::ALL
            .into_iter()
            .fold(RuntimeInvariantReport::default(), |report, invariant| report.count(invariant, 0));
        assert_eq!(clean.verify(), Ok(()));
        for invariant in ZeroPerRun::ALL {
            let violation = clean.clone().count(invariant, 1).verify().unwrap_err();
            assert_eq!(violation.broken, [invariant]);
            assert!(violation.to_string().contains(invariant.name()));
        }
        let violation = RuntimeInvariantReport::default().verify().unwrap_err();
        assert_eq!(violation.unmeasured.len(), 13, "an empty report proves nothing");
    }

    #[test]
    fn a_step_the_engine_told_of_twice_is_one_and_a_contradiction_is_none() {
        let diagnostics = RuntimeDiagnostics::default();
        let step = |request_id, step_id: &str, duration_us| PermissionStep {
            request_id,
            step_id: step_id.to_owned(),
            duration_us,
            cache: PermissionCache::Hit,
            outcome: PermissionOutcome::Ok,
        };
        let [first, second] = [1, 2].map(EngineGeneration::new);
        for _ in 0..2 {
            diagnostics.record_engine_permission(first, step(1, "msg_one", 700));
        }
        diagnostics.record_engine_permission(second, step(1, "msg_one", 900));
        let sound = [(first, step(1, "msg_one", 700)), (second, step(1, "msg_one", 900))];
        assert_eq!(diagnostics.engine_permissions(), sound, "another engine counts from the start again");
        assert_eq!(diagnostics.contested_engine_permissions(), 0);

        let contradictions = [step(1, "msg_one", 701), step(1, "msg_two", 700), step(3, "msg_one", 700)];
        for contradiction in contradictions {
            let diagnostics = RuntimeDiagnostics::default();
            diagnostics.record_engine_permission(first, step(1, "msg_one", 700));
            diagnostics.record_engine_permission(first, contradiction);
            diagnostics.record_engine_permission(first, step(1, "msg_one", 700));
            assert_eq!((diagnostics.engine_permissions(), diagnostics.contested_engine_permissions()), (vec![], 1));
        }
    }

    #[test]
    fn kept_entries_are_bounded_while_counters_are_not() {
        let diagnostics = RuntimeDiagnostics::default();
        let mut span = CorrelationSpan::acquired(
            ResourceKind::Engine,
            &record(ActivationPolicy::OnDemand, ActivationReason::UserAction),
            0,
            true,
            1,
        );
        for index in 0..(KEPT + 5) {
            span.lease_count = index;
            diagnostics.record_span(span.clone());
        }
        let spans = diagnostics.spans();
        assert_eq!((spans.len(), spans[0].lease_count), (KEPT, 5));
    }
}
