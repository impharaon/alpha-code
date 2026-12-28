//! G7 (C4, ADR-059#runtime, AC-04, AC-13, AC-14, RT-01..RT-15, RX-01): what the runtime does with a
//! resource from its first request to its confirmed end. Time is a manual clock, starts and stops
//! run when the test says so, and every adapter counts, so each interleaving here is chosen and none
//! depends on how fast the computer is.
//!
//! `scripts/native-architecture/g7.ts` keeps this file complete: every listed transition, resource
//! kind, change a send rests on and zero-per-run invariant is exercised here, and no test is skipped.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/processes.rs"]
mod processes;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command as Program, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codepuppy_account::Command as AccountCommand;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, RunPhase, ScheduleSpec, TurnOutcome};

use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalRequestId, AutomationId, EngineGeneration, EnginePurpose, InstallScope, MessageId, RequestId,
    ServerOwner, SessionId, WindowId,
};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::models::{ModelSource, ProviderId};
use codepuppy_contracts::ports::{ClockPort, ManualClock, SequentialIdMint};
use codepuppy_contracts::primitives::{AmbiguousCause, EpochFence, LeaseOwner, Redacted, UtcTimestamp};
use codepuppy_contracts::runtime::{
    ActivationPolicy, ActivationReason, ActivationRecord, ActivationState, AuthorizationState, InstallationState,
    LifecycleScope, RuntimeState, StartupPhase, TransitionError,
};
use codepuppy_contracts::session::{
    DefiniteSendError, PromptAdmission, PromptDelivery, PromptSubmissionSnapshot, SendFailure,
};
use codepuppy_desktop::composition::engine::{EngineAnswer, EngineDemand, EnginePoll, EngineSite, LazyEngine};
use codepuppy_desktop::runtime::diagnostics::{ActivationEntry, StopReason};
use codepuppy_desktop::runtime::resource_registry::{
    CapabilityFacts, DataRootKey, KeyBase, KeyPart, RuntimeWork, ScopeField,
};
use codepuppy_desktop::runtime::{
    AcquireError, AcquireRequest, Acquisition, FenceChange, IdleLimit, Leased, ReapPolicy, ResourceDriver, ResourceKey,
    ResourceKind, ResourceRegistry, RuntimeDiagnostics, RuntimeInvariantReport, StartContext, StartFailure, StopReport,
    TaskExecutor, TaskSubmitError, WaiterId, WaiterPoll, ZeroPerRun,
};
use codepuppy_desktop::{
    CompositionProfile, DesktopHost, HostError, LaunchMode, LaunchOptions, Surface, WindowShell, claim_data_root,
};
use codepuppy_engine::EngineLiveNotification;
use codepuppy_extensions::standing::PackageRuntimeState;
use codepuppy_models::custom_providers::CustomProviderEdit;
use codepuppy_permissions::ApprovalReplyPort;
use codepuppy_platform::{HandedLaunch, HostTarget, InstanceClaim, claim_instance, host_target};
use codepuppy_session::timeline::{EventSeq, HistoryExecution, HistorySnapshot, LiveEvent, LiveOutcome, TimelineEvent};
use codepuppy_session::{EngineControl, EngineControlPort, PromptReceipt, PromptReconcilePort, ReconcileOutcome};
use codepuppy_storage::packages_db::PackageKey;
use codepuppy_ui::Command;
use codepuppy_ui::host::{CloseResponse, Env, Key, KeyEvent, Mods, Runtime, Tx};
use feature_customization::FeatureAction as CustomizationAction;
use feature_models::{FeatureAction as ModelsAction, PickerAction};
use feature_settings::{FeatureAction as SettingsAction, SettingsSectionTab};
use fixtures::endpoint;
use packages::{content, definition, file_node, host_code, install, install_with_skills, pid, reseal};
use processes::{ENDS_WITHIN, Started, open_application};
use production::*;
use serde_json::Value;
use support::*;

const TRANSITIONS: &str = include_str!("../../../scripts/native-architecture/baseline/runtime-transitions.json");
const RESOURCES: &str = include_str!("../../../scripts/native-architecture/baseline/runtime-resources.json");
const COMPONENTS: &str = include_str!("../../../scripts/native-architecture/baseline/runtime-components.json");
const BENCHMARKS: &str = include_str!("../../../scripts/native-architecture/baseline/runtime-benchmarks.json");

fn baseline(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn texts(value: &Value) -> Vec<&str> {
    value.as_array().unwrap().iter().map(|item| item.as_str().unwrap()).collect()
}

// ── the counting adapter ────────────────────────────────────────────────────────────────────

/// Holds starts and stops until the test runs them, in the order the test chooses.
#[derive(Default)]
struct Steps {
    queue: Mutex<VecDeque<RuntimeWork>>,
}

impl Steps {
    fn waiting(&self) -> usize {
        self.queue.lock().unwrap().len()
    }

    /// Lets the oldest start or stop return.
    fn run_oldest(&self) {
        let work = self.queue.lock().unwrap().pop_front().expect("nothing is running");
        work();
    }

    /// Lets the newest start or stop return, overtaking the ones before it.
    fn run_newest(&self) {
        let work = self.queue.lock().unwrap().pop_back().expect("nothing is running");
        work();
    }

    fn run_all(&self) {
        while self.waiting() > 0 {
            self.run_oldest();
        }
    }
}

impl TaskExecutor for Steps {
    fn execute(&self, _label: &'static str, work: RuntimeWork) -> Result<(), TaskSubmitError> {
        self.queue.lock().unwrap().push_back(work);
        Ok(())
    }
}

/// Starts instances that are only numbers and keeps count of them, by key and by kind.
#[derive(Default)]
struct Adapter {
    next: AtomicUsize,
    alive: Mutex<HashMap<ResourceKey, Vec<usize>>>,
    started: Mutex<BTreeMap<ResourceKind, usize>>,
    /// Starts under a key whose instance was still alive.
    duplicates: Mutex<BTreeMap<ResourceKind, u64>>,
    releases: AtomicUsize,
    disconnects: AtomicUsize,
    /// While set, a stop cannot confirm that the instance is gone.
    unconfirmed: AtomicBool,
    fail_next: Mutex<Option<StartFailure>>,
    /// Starts that were told nobody needs them any more by the time they returned.
    told_to_give_up: AtomicUsize,
}

impl Adapter {
    fn started(&self, kind: ResourceKind) -> usize {
        self.started.lock().unwrap().get(&kind).copied().unwrap_or(0)
    }

    fn duplicates(&self, kinds: &[ResourceKind]) -> u64 {
        self.duplicates.lock().unwrap().iter().filter(|(kind, _)| kinds.contains(kind)).map(|(_, count)| count).sum()
    }

    fn releases(&self) -> usize {
        self.releases.load(Ordering::SeqCst)
    }

    fn disconnects(&self) -> usize {
        self.disconnects.load(Ordering::SeqCst)
    }

    /// Instances this process started that are still alive.
    fn owned_children(&self) -> u64 {
        let alive = self.alive.lock().unwrap();
        alive.iter().filter(|(key, _)| key.is_managed()).map(|(_, instances)| instances.len() as u64).sum()
    }

    fn forget(&self, handle: usize) {
        for instances in self.alive.lock().unwrap().values_mut() {
            instances.retain(|instance| *instance != handle);
        }
    }
}

impl ResourceDriver<usize> for Adapter {
    fn start_instance(&self, context: &StartContext) -> Result<usize, StartFailure> {
        if context.cancel.is_cancelled() {
            self.told_to_give_up.fetch_add(1, Ordering::SeqCst);
        }
        if let Some(failure) = self.fail_next.lock().unwrap().take() {
            return Err(failure);
        }
        let kind = context.key.kind();
        let instance = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        *self.started.lock().unwrap().entry(kind).or_default() += 1;
        let mut alive = self.alive.lock().unwrap();
        let instances = alive.entry(context.key.clone()).or_default();
        if !instances.is_empty() {
            *self.duplicates.lock().unwrap().entry(kind).or_default() += 1;
        }
        instances.push(instance);
        Ok(instance)
    }

    fn stop_instance(&self, handle: &usize, _within_ms: u32) -> StopReport {
        if self.unconfirmed.load(Ordering::SeqCst) {
            return StopReport::Unconfirmed;
        }
        self.releases.fetch_add(1, Ordering::SeqCst);
        self.forget(*handle);
        StopReport::Released
    }

    fn disconnect_instance(&self, _handle: &usize) {
        self.disconnects.fetch_add(1, Ordering::SeqCst);
    }
}

// ── the registry under test ─────────────────────────────────────────────────────────────────

struct Bench {
    registry: ResourceRegistry<usize>,
    clock: Arc<ManualClock>,
    steps: Arc<Steps>,
    adapter: Arc<Adapter>,
}

fn registry_over(clock: &Arc<ManualClock>, steps: &Arc<Steps>, adapter: &Arc<Adapter>) -> ResourceRegistry<usize> {
    let registry = ResourceRegistry::new(
        clock.clone(),
        Arc::new(SequentialIdMint::default()),
        steps.clone(),
        Arc::new(RuntimeDiagnostics::default()),
    );
    for kind in ResourceKind::ALL {
        registry.register_driver(kind, adapter.clone());
    }
    registry
}

fn bench() -> Bench {
    let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(0)));
    let (steps, adapter) = (Arc::new(Steps::default()), Arc::new(Adapter::default()));
    Bench { registry: registry_over(&clock, &steps, &adapter), clock, steps, adapter }
}

fn base() -> KeyBase {
    KeyBase::local(BuildChannel::Dev, DataRootKey::of_path(Path::new("/data/root")))
}

fn engine_of(epoch: u64, manager: ServerOwner) -> ResourceKey {
    let base = KeyBase { account_epoch: KeyPart::Known(AccountEpoch::new(epoch)), manager, ..base() };
    let scope = [(ScopeField::ServerId, "local"), (ScopeField::Projection, "interactive")];
    ResourceKey::new(ResourceKind::Engine, base, &scope).unwrap()
}

fn engine(epoch: u64) -> ResourceKey {
    engine_of(epoch, ServerOwner::Managed)
}

/// A key of `kind` with every identifier its scope names.
fn any_key(kind: ResourceKind) -> ResourceKey {
    let scope: Vec<(ScopeField, &str)> = kind.scope().iter().map(|field| (*field, "one")).collect();
    if kind.is_shared() {
        ResourceKey::new(kind, base(), &scope).unwrap()
    } else {
        ResourceKey::unshared(kind, base(), &scope, "one").unwrap()
    }
}

fn because(policy: ActivationPolicy, reason: ActivationReason) -> ActivationRecord {
    let trigger = RequestId::new("req-g7").unwrap();
    ActivationRecord::new(policy, reason, LifecycleScope::Application, trigger, "component").unwrap()
}

fn asked() -> ActivationRecord {
    because(ActivationPolicy::OnDemand, ActivationReason::UserAction)
}

fn window(id: u64) -> LeaseOwner {
    LeaseOwner::Window { id: WindowId::new(id) }
}

const WAIT_MS: u32 = 60_000;

impl Bench {
    fn ask(&self, key: &ResourceKey, owner: LeaseOwner) -> Result<Acquisition<usize>, AcquireError> {
        self.registry.acquire(AcquireRequest { key: key.clone(), owner, activation: asked(), wait_ms: WAIT_MS })
    }

    fn waits(&self, key: &ResourceKey, owner: LeaseOwner) -> WaiterId {
        match self.ask(key, owner).unwrap() {
            Acquisition::Waiting(waiter) => waiter,
            Acquisition::Ready(leased) => panic!("the resource was already there: {leased:?}"),
        }
    }

    fn leased(&self, waiter: WaiterId) -> Leased<usize> {
        match self.registry.poll(waiter) {
            WaiterPoll::Ready(leased) => leased,
            other => panic!("no lease: {other:?}"),
        }
    }

    /// Asks, lets the start return and takes the lease.
    fn ready(&self, key: &ResourceKey, owner: LeaseOwner) -> Leased<usize> {
        let waiter = self.waits(key, owner);
        self.steps.run_all();
        self.leased(waiter)
    }

    fn state(&self, key: &ResourceKey) -> RuntimeState {
        self.registry.view(key).map_or(RuntimeState::Dormant, |view| view.state())
    }

    fn leases(&self, key: &ResourceKey) -> usize {
        self.registry.view(key).map_or(0, |view| view.occupancy.leases)
    }

    /// Moves the clock past the idle limit of `kind` and lets the registry look at it.
    fn idle(&self, kind: ResourceKind) {
        if let IdleLimit::AfterMillis(millis) = ReapPolicy::for_kind(kind).idle {
            self.clock.advance_millis(millis);
        }
        self.registry.tick();
    }
}

// ── the thirteen counts of a run ────────────────────────────────────────────────────────────

/// What one run was seen to do. Every number comes from an adapter, the host or the runtime's
/// diagnostics; none is assumed.
#[derive(Default)]
struct Seen {
    activations: Vec<ActivationEntry>,
    /// The kinds the run needed. Whatever else started was not used.
    used: Vec<ResourceKind>,
    /// Requests that left the process although nothing the run did needs the network.
    requests: u64,
    duplicate_starts: u64,
    duplicate_connections: u64,
    /// Package manifests read from the ledger between the press of a send and its end.
    scans_in_sends: u64,
    sync_network: u64,
    blocking_io: u64,
    lost_authorizations: u64,
    children_left: u64,
}

impl Seen {
    fn of(diagnostics: &RuntimeDiagnostics, used: &[ResourceKind]) -> Seen {
        Seen {
            activations: diagnostics.activations(),
            used: used.to_vec(),
            sync_network: diagnostics.frame().sync_network(),
            blocking_io: diagnostics.frame().blocking_io(),
            ..Seen::default()
        }
    }

    fn with_adapter(self, adapter: &Adapter) -> Seen {
        const CONNECTIONS: [ResourceKind; 3] = [ResourceKind::Connection, ResourceKind::Http, ResourceKind::Model];
        let others: Vec<ResourceKind> =
            ResourceKind::ALL.into_iter().filter(|kind| !CONNECTIONS.contains(kind)).collect();
        Seen {
            duplicate_starts: adapter.duplicates(&others),
            duplicate_connections: adapter.duplicates(&CONNECTIONS),
            children_left: adapter.owned_children(),
            ..self
        }
    }

    fn unused(&self, kinds: &[ResourceKind], until: StartupPhase) -> u64 {
        let counts = |entry: &&ActivationEntry| {
            entry.phase <= until && entry.kind.is_some_and(|kind| kinds.contains(&kind) && !self.used.contains(&kind))
        };
        self.activations.iter().filter(counts).count() as u64
    }

    fn report(&self) -> RuntimeInvariantReport {
        use ResourceKind as K;
        use StartupPhase::{L2, L4};
        RuntimeInvariantReport::default()
            .count(ZeroPerRun::UnusedPluginBlockingLoads, self.unused(&[K::Plugin], L2))
            .count(ZeroPerRun::UnusedPluginProcesses, self.unused(&[K::Plugin, K::Service], L4))
            .count(ZeroPerRun::UnusedConnections, self.unused(&[K::Connection, K::Http, K::Model], L4) + self.requests)
            .count(ZeroPerRun::UnusedOfficeProcesses, self.unused(&[K::Document], L4))
            .count(ZeroPerRun::UnusedMediaProcesses, self.unused(&[K::Job], L4))
            .count(ZeroPerRun::UnusedDockerProcesses, self.unused(&[K::Container], L4))
            .count(ZeroPerRun::DuplicateSharedStarts, self.duplicate_starts)
            .count(ZeroPerRun::DuplicateSharedConnections, self.duplicate_connections)
            .count(ZeroPerRun::FullManifestScansPerSend, self.scans_in_sends)
            .count(ZeroPerRun::UiSyncNetwork, self.sync_network)
            .count(ZeroPerRun::UiBlockingIo, self.blocking_io)
            .count(ZeroPerRun::IdleAuthorizationLoss, self.lost_authorizations)
            .count(ZeroPerRun::OwnedChildrenAfterExit, self.children_left)
    }
}

/// Saves the user's own key of the provider whose models the engine of these tests registers: without one
/// nothing is sent to it.
fn save_own_key(host: &DesktopHost) {
    save_key_of(host, "deepseek");
}

fn save_key_of(host: &DesktopHost, provider: &str) {
    let (provider, api_key) = (ProviderId::new(provider).unwrap(), Redacted::new(String::from("sk-own")));
    let account = host.account_service().unwrap();
    // Off the thread that draws, as the page saves it.
    let save = move || account.apply(AccountCommand::SetByokKey { provider, api_key }).unwrap();
    std::thread::spawn(save).join().unwrap();
    host.account_changed();
}

// ── 1. idle packages cost nothing ───────────────────────────────────────────────────────────

#[test]
fn installed_packages_nobody_uses_cost_a_start_and_three_sends_nothing() {
    let root = TempRoot::new("g7-idle-packages", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    // The user's own key: no part of this run needs an account or the network.
    outside.engine.registers(&[(BYOK, "deepseek-chat")]);
    let mut installed = 0;
    for count in [0, 10, 50, 100] {
        let filling = outside.start(&root);
        for index in installed..count {
            let package = install(&definition(&format!("idle-{index}")), false, false);
            install_with_skills(&filling, &root.compose().layout, &package);
        }
        drop(filling);
        installed = count;

        let started = outside.engine.start_count();
        let host = outside.start(&root);
        let (window, rt) = open_drawn(&host, Surface::Models);
        poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
        let restored = host.manifest_scans();
        assert_eq!(restored, count, "each committed manifest is read once, after the first frame");
        // The engine is warmed up, with packages and without, and the three messages go to that one.
        let engines = |host: &DesktopHost| host.resource_states(ResourceKind::Engine);
        poll_until(&host, "the warm-up", |host| engines(host) == [RuntimeState::Ready]);
        for kind in ResourceKind::ALL.into_iter().filter(|kind| *kind != ResourceKind::Engine) {
            assert_eq!(host.resource_states(kind), [], "{kind:?} started with {count} idle packages");
        }
        assert_eq!(outside.engine.start_count(), started + 1);
        assert_eq!(engine_asked_for(&host), [ActivationReason::Prewarm]);

        save_own_key(&host);
        let model = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
        host.models_action(window, ModelsAction::Select(model)).unwrap();
        for text in ["one", "two", "three"] {
            press_send(&host, window, text);
            host.flush_background();
        }
        assert_eq!(outside.engine.start_count(), started + 1, "three sends share one engine");
        assert_eq!(host.runtime_diagnostics().unintended_activations(), 0);

        let live = host.resource_states(ResourceKind::Engine).len() as u64;
        let ended = host.shutdown(Duration::from_secs(5));
        let seen = Seen {
            requests: outside.http.sent().len() as u64,
            duplicate_starts: (outside.engine.start_count() - started - 1) as u64,
            duplicate_connections: live - 1,
            scans_in_sends: host.manifest_scans() - restored,
            children_left: ended.owned_children_remaining as u64,
            ..Seen::of(&host.runtime_diagnostics(), &[ResourceKind::Engine])
        };
        assert_eq!(seen.report().verify(), Ok(()), "with {count} idle packages");
        drop(rt);
    }
}

// ── what a send rests on ────────────────────────────────────────────────────────────────────

/// What a send went out on: the engines there were by then, by their generations, and what the last of them reads
/// of the packages, by their names, and of the projects the user trusts.
#[derive(Debug, PartialEq)]
struct Sent {
    engines: Vec<EngineGeneration>,
    packages: BTreeMap<String, Value>,
    trust: Value,
}

impl Sent {
    /// What is not as it was in `before`.
    fn since<'a>(&'a self, before: &'a Sent) -> Vec<&'a str> {
        let names = self.packages.keys().chain(before.packages.keys()).collect::<BTreeSet<_>>().into_iter();
        let packages = names.filter(|name| self.packages.get(*name) != before.packages.get(*name));
        let rest = [("engine", self.engines.last() != before.engines.last()), ("trust", self.trust != before.trust)];
        rest.into_iter()
            .filter(|(_, differs)| *differs)
            .map(|(name, _)| name)
            .chain(packages.map(String::as_str))
            .collect()
    }
}

/// A listed change, what of a send differs after it, and what makes it.
type Change<'a> = (&'a str, &'a [&'a str], &'a dyn Fn());

/// `definition` with one more file.
fn with_a_file(mut definition: Value) -> Value {
    definition["tree"].as_array_mut().unwrap().push(file_node("NOTES.md", b"a later version"));
    reseal(&mut definition);
    definition
}

/// Each change of `runtime-components.json` `invalidateOn` that is made in the application, made here the way
/// the user or the application makes it. The next send goes out on it, everything else is as it was, and no send
/// reads the packages again. The others are made in the engine, whose list of tools `g7.ts` asks for them; it
/// also sees to it that none is missing in both.
#[test]
fn a_change_is_what_the_next_send_goes_out_on_and_costs_nothing_else() {
    let root = TempRoot::new("g7-changes", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    outside.engine.registers(&[(BYOK, "deepseek-chat")]);
    let host = outside.start(&root);
    let (window, _rt) = open_drawn(&host, Surface::Models);
    save_own_key(&host);
    save_key_of(&host, "zhipuai");
    poll_until(&host, "the window's folder", |host| host.chat(window).is_some());
    let project = host.workspaces_snapshot().open[0].project.clone();
    for definition in [definition("kit"), definition("other"), host_code("guard")] {
        install_with_skills(&host, &root.compose().layout, &install(&definition, false, false));
    }
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();

    let layout = root.compose().layout;
    let sends = Cell::new(0);
    // Sends one message, whose turn is over in the history of its engine.
    let send = || {
        let (scans, number) = (host.manifest_scans(), sends.replace(sends.get() + 1) + 1);
        press_send(&host, window, "go on");
        host.flush_background();
        let submitted = outside.engine.prompts.submitted();
        assert_eq!(submitted.len(), number, "it went out");
        assert_eq!(host.manifest_scans(), scans, "a send reads no manifest");
        let engines: Vec<_> = outside.engine.starts.lock().unwrap().iter().map(|start| start.generation).collect();
        let ended = HistorySnapshot {
            generation: *engines.last().unwrap(),
            seq: EventSeq::new(number as u64),
            messages: Vec::new(),
            execution: HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: None,
            last_model: None,
        };
        host.session_history(submitted[number - 1].session_id.clone().unwrap(), ended).unwrap();
        let told: Value =
            serde_json::from_slice(&std::fs::read(layout.path(LayoutKey::RuntimeSnapshot)).unwrap()).unwrap();
        let packages = told["packages"].as_array().unwrap().iter();
        let packages = packages.map(|package| (package["packageId"].as_str().unwrap().to_owned(), package.clone()));
        Sent { engines, packages: packages.collect(), trust: told["projectTrust"].clone() }
    };

    let changes: [Change; 7] = [
        ("packageDigest", &["acme:kit"], &|| {
            install_with_skills(&host, &layout, &install(&with_a_file(definition("kit")), false, false));
        }),
        ("configRevision", &["engine"], &|| {
            host.edit_custom_providers(CustomProviderEdit::Add(endpoint("lab", "https://lab.example.test/v1")))
                .unwrap();
        }),
        ("authorization", &["acme:guard"], &|| {
            host.install_package(&install(&host_code("guard"), false, true)).unwrap();
        }),
        ("credentialEpoch", &["engine"], &|| {
            host.picker_action(window, PickerAction::RemoveByokKey(ProviderId::new("zhipuai").unwrap())).unwrap();
            host.flush_background();
        }),
        ("accountEpoch", &["engine"], &|| sign_in(&host, &outside, window, "acct_g7")),
        ("workspaceTrust", &["trust"], &|| {
            host.customization_action(window, CustomizationAction::GrantProjectTrust(project.clone())).unwrap();
            host.flush_background();
        }),
        ("engineGeneration", &["engine"], &|| {
            outside.idle();
            poll_until(&host, "the idle stop", |host| {
                host.resource_states(ResourceKind::Engine).iter().all(|state| *state == RuntimeState::Dormant)
            });
        }),
    ];
    let listed = baseline(COMPONENTS);
    let mut here = texts(&listed["invalidateOn"]);
    here.retain(|listed| changes.iter().any(|(axis, ..)| axis == listed));
    assert_eq!(changes.map(|(axis, ..)| axis).to_vec(), here, "each is a listed one, in the listed order");

    for (axis, changed, make) in changes {
        let before = send();
        assert_eq!(send(), before, "before {axis}: nothing changed");
        make();
        let after = send();
        assert_eq!(after.since(&before), changed, "{axis}");
        assert_eq!(send(), after, "{axis}: the send after that finds it all as it is");
    }
    assert_eq!(host.shutdown(Duration::from_secs(5)).owned_children_remaining, 0);
}

// ── 2. shared starts, leases and idleness ───────────────────────────────────────────────────

#[test]
fn two_windows_share_one_start_and_either_may_leave() {
    for kind in [ResourceKind::Engine, ResourceKind::Connection] {
        let bench = bench();
        let key = if kind == ResourceKind::Engine { engine(1) } else { any_key(kind) };
        let facts = CapabilityFacts {
            installation: InstallationState::Installed,
            activation: ActivationState::Enabled,
            authorization: AuthorizationState::Authorized,
            committed_digest: Some(content(&definition("kit"))),
            loaded_digest: Some(content(&definition("kit"))),
        };
        bench.registry.describe(&key, facts);

        // The first window gives up while the start is on its way; the second still waits.
        let first = bench.waits(&key, window(1));
        let second = bench.waits(&key, window(2));
        assert!(bench.registry.cancel_waiter(first));
        assert_eq!(bench.state(&key), RuntimeState::Starting, "the other window still wants it");
        assert_eq!(bench.registry.poll(first), WaiterPoll::Failed(AcquireError::Cancelled));
        let again = bench.waits(&key, window(1));
        assert_eq!(bench.steps.waiting(), 1, "however many ask, one start runs");
        bench.steps.run_all();
        let (one, two) = (bench.leased(again), bench.leased(second));
        assert_eq!(one.handle, two.handle);
        assert_ne!(one.lease.lease_id, two.lease.lease_id, "each window holds a lease of its own");
        assert_eq!(one.lease.generation, two.lease.generation);
        assert_eq!(bench.adapter.started(kind), 1);

        // Leases keep it, one by one, however long nothing happens.
        bench.registry.release(&key, &one.lease).unwrap();
        assert_eq!(bench.registry.release(&key, &one.lease), Err(TransitionError::LeaseMismatch), "one release each");
        bench.idle(kind);
        assert_eq!((bench.state(&key), bench.leases(&key)), (RuntimeState::Ready, 1), "the second window holds it");
        bench.registry.release(&key, &two.lease).unwrap();
        assert_eq!(bench.state(&key), RuntimeState::Ready, "idleness is not the end yet");
        bench.idle(kind);
        assert_eq!(bench.state(&key), RuntimeState::Stopping);
        bench.steps.run_all();

        let capability = bench.registry.view(&key).unwrap().capability;
        assert_eq!((capability.runtime, bench.adapter.releases()), (RuntimeState::Dormant, 1));
        assert_eq!(capability.authorization, AuthorizationState::Authorized);
        assert_eq!(
            (capability.committed_digest, capability.loaded_digest),
            (facts.committed_digest, facts.loaded_digest)
        );
        assert!(!capability.pending_reload(), "a resource that rests is not one that must be reloaded");
        assert_eq!(bench.registry.diagnostics().stops(), BTreeMap::from([(StopReason::Idle, 1)]));

        let seen = Seen::of(bench.registry.diagnostics(), &[kind]).with_adapter(&bench.adapter);
        assert_eq!(seen.report().verify(), Ok(()));
    }
}

/// What a user would have to give or do again if reclaiming an engine lost it.
#[derive(Debug, PartialEq)]
struct Kept {
    account: Option<String>,
    epoch: AccountEpoch,
    package: Option<PackageRuntimeState>,
    draft: String,
    page: Option<codepuppy_ui::Node>,
}

fn kept(host: &DesktopHost, window: WindowId, package: &PackageKey) -> Kept {
    Kept {
        account: account_of(host),
        epoch: host.account_snapshot().unwrap().epoch,
        package: host.package_state(&package.id, &package.scope),
        draft: host.draft(window),
        page: host.page(window),
    }
}

#[test]
fn reclaiming_an_idle_engine_loses_no_sign_in_package_or_draft() {
    let root = TempRoot::new("g7-idle-engine", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    outside.engine.registers(&[(PLATFORM, "fable")]);
    let host = outside.start(&root);
    let (window, _rt) = open_drawn(&host, Surface::Models);
    after_the_warm_up(&host, &outside);
    sign_in(&host, &outside, window, "acct_g7");
    pick_platform_model(&host, window);
    press_send(&host, window, "work");
    host.flush_background();

    let kit = PackageKey { id: pid("acme:kit"), scope: InstallScope::Global };
    install_with_skills(&host, &root.compose().layout, &install(&definition("kit"), false, false));
    let session = outside.engine.prompts.submitted()[0].session_id.clone().unwrap();
    let generation = outside.engine.started()[0].generation;
    let ended = LiveEvent { generation, seq: EventSeq::new(1), event: TimelineEvent::ExecutionIdle };
    host.session_live_event(session, ended);
    host.conversation_action(window, feature_conversation::FeatureAction::EditDraft(String::from("half a thought")))
        .unwrap();
    let before = kept(&host, window, &kit);
    assert_eq!((before.package, before.draft.as_str()), (Some(PackageRuntimeState::Active), "half a thought"));

    outside.idle();
    poll_until(&host, "the idle stop", |_| outside.engine.stop_count() == 1);
    poll_until(&host, "dormancy", |host| {
        host.resource_states(ResourceKind::Engine).iter().all(|state| *state == RuntimeState::Dormant)
    });
    let after = kept(&host, window, &kit);
    assert_eq!(after, before);
    let (asked, scans) = (outside.keys.asked(), host.manifest_scans());
    host.models_action(window, ModelsAction::Send).unwrap();
    host.flush_background();
    assert_eq!(outside.engine.prompts.submitted().len(), 2, "the next send needs no new sign-in");
    assert_eq!(outside.keys.asked(), asked, "nor the key store");

    let ended = host.shutdown(Duration::from_secs(5));
    let seen = Seen {
        duplicate_starts: (outside.engine.start_count() - 2) as u64,
        scans_in_sends: host.manifest_scans() - scans,
        lost_authorizations: u64::from(after.account != before.account) + u64::from(after.package != before.package),
        children_left: ended.owned_children_remaining as u64,
        ..Seen::of(&host.runtime_diagnostics(), &[ResourceKind::Engine])
    };
    assert_eq!(seen.report().verify(), Ok(()));
}

/// U-28: a chat and a scheduled run beside it use one engine. It stays for whichever goes on, and ends
/// once neither needs it.
#[test]
fn a_chat_and_a_scheduled_run_share_one_engine_that_ends_when_both_are_done() {
    let root = TempRoot::new("g7-shared-engine", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    outside.engine.registers(&[(PLATFORM, "fable")]);
    let host = outside.start(&root);
    let (window, _rt) = open_drawn(&host, Surface::Models);
    after_the_warm_up(&host, &outside);
    sign_in(&host, &outside, window, "acct_g7");
    pick_platform_model(&host, window);
    press_send(&host, window, "work");
    host.flush_background();
    let session = outside.engine.prompts.submitted()[0].session_id.clone().unwrap();
    let generation = outside.engine.started()[0].generation;
    let says =
        |seq, event| host.session_live_event(session.clone(), LiveEvent { generation, seq: EventSeq::new(seq), event });
    says(1, TimelineEvent::ExecutionStarted { turn_id: None });

    host.upsert_automation(hourly_brief(&outside)).unwrap();
    outside.clock.advance_millis(3_600_000);
    assert_eq!(host.tick_automations(), Ok(1));
    let running = || {
        let runs = host.automation_snapshot().unwrap().runs;
        runs.iter().find(|run| matches!(run.phase, RunPhase::Running { .. })).map(|run| run.run_id.clone())
    };
    let run = running().expect("the due slot runs");
    let engines = || (outside.engine.start_count(), outside.engine.stop_count());
    assert_eq!(engines(), (1, 0), "a second engine started beside the chat");

    says(2, TimelineEvent::ExecutionIdle);
    outside.idle();
    host.poll_background();
    assert_eq!((engines(), running()), ((1, 0), Some(run.clone())), "the run keeps the engine it is on");
    host.settle_automation(&run, TurnOutcome::Cancelled).unwrap();
    outside.idle();
    poll_until(&host, "the idle stop", |_| outside.engine.stop_count() == 1);
    assert_eq!(engines(), (1, 1));
    assert_eq!(host.shutdown(Duration::from_secs(5)).owned_children_remaining, 0);
}

#[test]
fn an_end_of_an_earlier_engine_or_one_already_known_leaves_the_running_turn_its_engine() {
    let root = TempRoot::new("g7-turn-owner", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    outside.engine.registers(&[(PLATFORM, "fable")]);
    let host = outside.start(&root);
    let (window, _rt) = open_drawn(&host, Surface::Models);
    after_the_warm_up(&host, &outside);
    sign_in(&host, &outside, window, "acct_g7");
    pick_platform_model(&host, window);
    let send = |text| {
        press_send(&host, window, text);
        host.flush_background();
        outside.engine.prompts.submitted().pop().unwrap().session_id.unwrap()
    };
    let says = |session: &SessionId, generation, seq, event| {
        host.session_live_event(session.clone(), LiveEvent { generation, seq: EventSeq::new(seq), event })
    };
    // Whether the engine is still there once every idle limit passed.
    let kept = || {
        outside.idle();
        host.poll_background();
        host.resource_states(ResourceKind::Engine) == [RuntimeState::Ready]
    };
    let started = || TimelineEvent::ExecutionStarted { turn_id: None };

    // One engine: the end of the first turn is reported a second time while the second turn runs.
    let session = send("first");
    let first = outside.engine.started()[0].generation;
    assert_eq!(says(&session, first, 1, started()), LiveOutcome::Applied);
    assert_eq!(says(&session, first, 2, TimelineEvent::ExecutionIdle), LiveOutcome::Applied);
    assert_eq!(send("second"), session);
    assert_eq!(says(&session, first, 2, TimelineEvent::ExecutionIdle), LiveOutcome::DroppedOutOfOrder);
    assert!(kept(), "an end the timeline refused ended the turn that runs now");
    assert_eq!(says(&session, first, 3, TimelineEvent::ExecutionIdle), LiveOutcome::Applied);
    assert!(!kept(), "the end of the turn itself lets the engine go");
    poll_until(&host, "the idle stop", |_| outside.engine.stop_count() == 1);

    // Two engines: the first one's last word arrives while the second one runs a turn.
    poll_until(&host, "dormancy", |host| host.resource_states(ResourceKind::Engine) != [RuntimeState::Stopping]);
    assert_eq!(send("third"), session);
    let second = outside.engine.started()[1].generation;
    assert!(second > first);
    assert_ne!(says(&session, first, 4, TimelineEvent::ExecutionIdle), LiveOutcome::Buffered);
    assert!(kept(), "an end the first engine reported ended a turn of the second");
    assert_eq!(host.shutdown(Duration::from_secs(5)).owned_children_remaining, 0);
}

// ── 3. a start nobody wants any more ────────────────────────────────────────────────────────

#[test]
fn a_start_its_only_waiter_gave_up_ends_dormant_and_its_late_instance_is_disposed_of() {
    let bench = bench();
    let key = engine(1);
    let only = bench.waits(&key, window(1));
    assert_eq!(bench.state(&key), RuntimeState::Starting);
    assert!(bench.registry.cancel_waiter(only));
    assert_eq!(bench.state(&key), RuntimeState::Stopping, "the start still runs, so it is not over yet");
    bench.steps.run_oldest();
    assert_eq!(bench.adapter.told_to_give_up.load(Ordering::SeqCst), 1, "the start was told to give up");
    assert_eq!(bench.adapter.owned_children(), 1, "it returned an instance all the same");
    assert_eq!(bench.leases(&key), 0, "nobody gets it");
    bench.steps.run_all();
    assert_eq!((bench.state(&key), bench.adapter.releases()), (RuntimeState::Dormant, 1));
    assert_eq!(bench.registry.poll(only), WaiterPoll::Failed(AcquireError::Cancelled));

    let fresh = bench.ready(&key, window(1));
    assert_eq!(fresh.handle, 2, "the next request gets an instance of its own");
    bench.registry.release(&key, &fresh.lease).unwrap();
    bench.idle(ResourceKind::Engine);
    bench.steps.run_all();
    let seen = Seen::of(bench.registry.diagnostics(), &[ResourceKind::Engine]).with_adapter(&bench.adapter);
    assert_eq!(seen.report().verify(), Ok(()));
}

// ── 4. a stop that does not end ─────────────────────────────────────────────────────────────

#[test]
fn a_stop_that_runs_out_of_time_is_quarantined_and_never_replaced_until_its_end_is_known() {
    let bench = bench();
    let key = engine(1);
    let leased = bench.ready(&key, window(1));
    bench.registry.release(&key, &leased.lease).unwrap();
    bench.idle(ResourceKind::Engine);
    assert_eq!(bench.state(&key), RuntimeState::Stopping);
    let waiting = bench.waits(&key, window(2));
    let limit = ReapPolicy::for_kind(ResourceKind::Engine).stop_within_ms;
    bench.clock.advance_millis(limit - 1);
    assert_eq!(bench.registry.poll(waiting), WaiterPoll::Pending);

    bench.clock.advance_millis(1);
    let told = bench.registry.poll(waiting);
    assert_eq!(told, WaiterPoll::Failed(AcquireError::StopTimedOut), "whoever waits is told why");
    let view = bench.registry.view(&key).unwrap();
    assert_eq!((view.state(), view.quarantined, view.waiters), (RuntimeState::Degraded, true, 0));
    // The old instance may still be alive: nothing starts beside it.
    for id in 2..5 {
        assert_eq!(bench.ask(&key, window(id)).unwrap_err(), AcquireError::Quarantined);
    }
    assert_eq!((bench.adapter.started(ResourceKind::Engine), bench.adapter.owned_children()), (1, 1));

    // The stop returns after all, and only now may a new instance start.
    bench.steps.run_all();
    assert_eq!((bench.state(&key), bench.adapter.owned_children()), (RuntimeState::Dormant, 0));
    let fresh = bench.ready(&key, window(2));
    assert_eq!((fresh.handle, bench.adapter.started(ResourceKind::Engine)), (2, 2));
    bench.registry.release(&key, &fresh.lease).unwrap();
    bench.idle(ResourceKind::Engine);
    bench.steps.run_all();
    let seen = Seen::of(bench.registry.diagnostics(), &[ResourceKind::Engine]).with_adapter(&bench.adapter);
    assert_eq!(seen.report().verify(), Ok(()));
}

#[test]
fn quitting_over_workers_that_never_return_ends_in_time_and_says_what_is_not_confirmed() {
    let root = TempRoot::new("g7-wedged-quit", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    outside.engine.registers(&[(BYOK, "deepseek-chat")]);
    let mut composed = outside.compose(&root, CompositionProfile::Production).unwrap();
    // A disk that never answers a commit. The watchdog only ends a test that hangs on it.
    let gate = Arc::new(CommitGate::default());
    CommitGate::watchdog(&gate, Duration::from_secs(4));
    composed.environment.settings =
        Some(Box::new(GatedSettings { inner: MemorySettings::default(), gate: Arc::clone(&gate) }));
    let host = composed.desktop_host(outside.config());
    let (window, rt) = open_drawn(&host, Surface::Models);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    save_own_key(&host);
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();
    // The choice is kept for the next start on another disk than the one that never answers.
    poll_until(&host, "the choice of the model", |host| host.pending_background_jobs() == 0);
    // An engine that never answers a prompt, and two edits the disk keeps.
    let prompts = outside.engine.prompts.hold();
    press_send(&host, window, "work");
    poll_until(&host, "the prompt", |_| prompts.entered() == 1);
    for size in [15, 16] {
        host.settings_action(window, SettingsAction::SetFontSize(size)).unwrap();
    }
    gate.wait_entered();
    // What the engine is asked beside the prompt it answers.
    let held = |host: &DesktopHost| host.pending_settings_writes() + host.pending_background_jobs();
    poll_until(&host, "the prompt and both edits alone", |host| held(host) == 3);

    let begun = Instant::now();
    let report = host.shutdown(Duration::from_millis(50));
    drop((rt, host));
    let took = begun.elapsed();
    assert!(took < Duration::from_millis(500), "quitting took {took:?}");
    assert!(!gate.rescued(), "quitting waited for the disk");
    assert_eq!((report.unconfirmed_work, report.work_not_begun), (2, 1), "none of it is said to have landed");
    gate.open();
    prompts.open();
}

// ── 5. account changes and the end of the application ───────────────────────────────────────

#[test]
fn a_late_result_of_the_earlier_account_changes_nothing_of_the_new_one() {
    let bench = bench();
    let (old, new) = (engine(1), engine(2));
    let waited = bench.waits(&old, window(1));
    assert_eq!(bench.registry.invalidate(&FenceChange::Account(AccountEpoch::new(2))), 1);
    assert_eq!(bench.registry.poll(waited), WaiterPoll::Failed(AcquireError::Fenced));
    assert_eq!(bench.ask(&old, window(1)).unwrap_err(), AcquireError::Fenced, "the earlier account is over");

    // The new account's engine is ready before the earlier one's start returns.
    let waiting = bench.waits(&new, window(1));
    bench.steps.run_newest();
    let leased = bench.leased(waiting);
    let before = bench.registry.view(&new).unwrap();
    bench.steps.run_oldest();
    assert_eq!(bench.adapter.owned_children(), 2, "the earlier start returned an instance");
    assert_eq!(bench.registry.view(&new).unwrap(), before);
    bench.steps.run_all();
    assert_eq!(bench.registry.view(&new).unwrap(), before, "neither its result nor its end touches the new one");
    assert_eq!((before.state(), before.occupancy.leases), (RuntimeState::Ready, 1));
    assert!(bench.registry.view(&old).is_none());
    assert_eq!((bench.adapter.releases(), bench.adapter.owned_children()), (1, 1), "only the late one was stopped");
    // The lease of the new account still counts and is still good for one release.
    bench.registry.release(&new, &leased.lease).unwrap();
    bench.idle(ResourceKind::Engine);
    bench.steps.run_all();
    let seen = Seen::of(bench.registry.diagnostics(), &[ResourceKind::Engine]).with_adapter(&bench.adapter);
    assert_eq!(seen.report().verify(), Ok(()));
}

#[test]
fn a_lease_nobody_picked_up_ends_with_its_instance_and_a_claimed_one_stays_releasable() {
    let bench = bench();
    // The account changes after the start returned and before one of its two waiters looked.
    let key = engine(1);
    let (claimed, unclaimed) = (bench.waits(&key, window(1)), bench.waits(&key, window(2)));
    bench.steps.run_all();
    let claimed = bench.leased(claimed);
    assert_eq!(bench.leases(&key), 2);
    bench.registry.invalidate(&FenceChange::Account(AccountEpoch::new(2)));
    assert_eq!(bench.leases(&key), 1, "a lease nobody holds is revoked with its instance");
    let told = bench.registry.poll(unclaimed);
    assert!(matches!(told, WaiterPoll::Failed(_)), "the earlier account's instance was handed out: {told:?}");
    assert_eq!(bench.registry.release(&key, &claimed.lease), Ok(()));
    bench.steps.run_all();

    // The instance breaks before its waiter looked.
    let key = engine(2);
    let unclaimed = bench.waits(&key, window(1));
    bench.steps.run_all();
    let generation = bench.registry.view(&key).unwrap().generation;
    bench.registry.report_fault(&key, generation).unwrap();
    let told = bench.registry.poll(unclaimed);
    assert!(matches!(told, WaiterPoll::Failed(_)), "a broken instance was handed out: {told:?}");
    bench.steps.run_all();
    assert_eq!(bench.state(&key), RuntimeState::Dormant);

    // The application quits before its waiter looked.
    let unclaimed = bench.waits(&key, window(1));
    bench.steps.run_all();
    bench.registry.shutdown_and_drain(Duration::ZERO);
    assert_eq!(bench.registry.poll(unclaimed), WaiterPoll::Failed(AcquireError::ShuttingDown));
    bench.steps.run_all();
    assert_eq!(bench.adapter.owned_children(), 0);
}

/// The engine of a host over `activator`, without the host.
fn lazy(activator: &Arc<CountingEngine>) -> Arc<LazyEngine> {
    let site = EngineSite {
        channel: BuildChannel::Dev,
        data_root: DataRootKey::of_path(&std::env::temp_dir()),
        account_epoch: AccountEpoch::new(1),
        generation: GENERATION,
    };
    let (ids, diagnostics) = (Arc::new(SequentialIdMint::default()), Arc::new(RuntimeDiagnostics::default()));
    Arc::new(LazyEngine::new(activator.clone(), site, clock(), ids, diagnostics))
}

fn submission(session: &SessionId) -> PromptSubmissionSnapshot {
    PromptSubmissionSnapshot {
        message_id: MessageId::new("msg_g7").unwrap(),
        session_id: Some(session.clone()),
        directory: support::workspace(),
        delivery: PromptDelivery::Queue,
        text: String::from("asked under the earlier account"),
        parts: Vec::new(),
        agent: None,
        tier: None,
        model: None,
        variant: None,
    }
}

#[test]
fn an_account_change_takes_the_engine_from_a_waiter_that_did_not_look_and_from_a_prompt_not_sent_yet() {
    let activator = CountingEngine::managed();
    let engine = lazy(&activator);
    let gate = activator.hold_starts();
    let ask = |id| match engine.request(window(id), EngineDemand::user("conversation.send")).unwrap() {
        EngineAnswer::Starting(starting) => starting,
        EngineAnswer::Ready(held) => panic!("the engine was already there: {held:?}"),
    };
    let (claimed, unclaimed) = (ask(1), ask(2));
    gate.open();
    let already_held = engine.wait(&claimed).unwrap();
    let key = engine.key(EnginePurpose::Interactive).unwrap();
    assert_eq!(engine.registry().view(&key).unwrap().occupancy.leases, 2, "the second answer is there, unread");

    activator.live.report(EngineLiveNotification::Connected);
    engine.account_changed(AccountEpoch::new(2));

    let told = engine.poll(&unclaimed);
    assert!(matches!(told, EnginePoll::Failed(_)), "the earlier account's engine was handed out: {told:?}");
    let session = SessionId::new("ses_1").unwrap();
    let receipt = engine.send(already_held, &submission(&session), None);
    assert_eq!(activator.prompts.submitted().len(), 0, "a prompt reached the engine of the earlier account");
    assert_eq!(receipt, PromptReceipt::unanswered());
    assert!(engine.running_turns().is_empty(), "nothing runs for it");
    assert_eq!(engine.notifications(GENERATION, 8), [], "what it still reports is not heard");
    assert_eq!(engine.registry().shutdown_and_drain(Duration::from_secs(5)).owned_children_remaining, 0);
}

/// The answer to a prompt can be lost, and the answer to the look that follows as well. A turn the
/// prompt may have started keeps its engine until somebody knows, and no longer.
#[test]
fn a_prompt_nobody_knows_the_engine_took_keeps_the_engine_until_that_is_known() {
    let activator = CountingEngine::managed();
    let engine = lazy(&activator);
    let session = SessionId::new("ses_1").unwrap();
    let key = engine.key(EnginePurpose::Interactive).unwrap();
    // Sends `message`; the engine's answers to it and to the look for it are scripted.
    let send = |message: &str, admission: PromptAdmission, looks: &[ReconcileOutcome]| -> EngineGeneration {
        activator.prompts.admissions.lock().unwrap().push_back(admission);
        activator.prompts.probes.lock().unwrap().extend(looks);
        let held = engine.request_blocking(window(1), EngineDemand::user("conversation.send")).unwrap();
        let generation = held.ports().generation;
        let message_id = MessageId::new(message).unwrap();
        engine.send(held, &PromptSubmissionSnapshot { message_id, ..submission(&session) }, None);
        generation
    };
    let look = |message| engine.probe_admitted(&session, &MessageId::new(message).unwrap());
    let kept = |what: &str, expected: bool| {
        assert_eq!(engine.running_turns().is_empty(), !expected, "{what}");
        let leases = engine.registry().view(&key).unwrap().occupancy.leases;
        assert_eq!(leases, usize::from(expected), "{what}");
    };
    let lost = || ambiguous(AmbiguousCause::Transport);
    let refused = || PromptAdmission::Rejected { failure: SendFailure::definite(DefiniteSendError::SessionNotFound) };
    let unknown = ReconcileOutcome::StillUnknown;

    send("msg_1", lost(), &[unknown, unknown, ReconcileOutcome::Absent]);
    kept("nobody knows whether the turn runs", true);
    assert_eq!(look("msg_1"), unknown);
    kept("nor after another look", true);
    assert_eq!(look("msg_1"), ReconcileOutcome::Absent);
    kept("the engine never had it", false);

    send("msg_2", lost(), &[ReconcileOutcome::Absent]);
    kept("the look that follows by itself says the same", false);
    send("msg_3", refused(), &[]);
    kept("a refusal needs no look", false);

    let generation = send("msg_4", lost(), &[unknown, ReconcileOutcome::Accepted]);
    assert_eq!(look("msg_4"), ReconcileOutcome::Accepted);
    kept("the turn was found", true);
    engine.turn_ended_in(&session, generation);
    kept("the end of the turn", false);

    let generation = send("msg_5", lost(), &[unknown, ReconcileOutcome::Absent]);
    engine.turn_started_in(&session, generation);
    assert_eq!(look("msg_5"), ReconcileOutcome::Absent);
    kept("a turn the engine reports runs, whichever prompt started it", true);
    engine.turn_ended_in(&session, generation);
    kept("the end of that turn", false);

    send("msg_6", lost(), &[unknown, ReconcileOutcome::Absent]);
    send("msg_7", refused(), &[]);
    kept("the refusal of a later prompt says nothing about the earlier one", true);
    assert_eq!(look("msg_6"), ReconcileOutcome::Absent);
    kept("neither was taken", false);
    assert_eq!(engine.registry().shutdown_and_drain(Duration::from_secs(5)).owned_children_remaining, 0);
}

/// The same account calls models another way: its endpoint moved or a key changed. The engine that
/// does not know ends with the work it has, and the prompt of another window waits for that.
#[test]
fn an_engine_that_calls_models_the_earlier_way_finishes_its_work_and_the_next_prompt_gets_another() {
    let activator = CountingEngine::managed();
    let engine = lazy(&activator);
    let prompt = || EngineDemand::user("conversation.send");
    let ask = |id| match engine.request(window(id), prompt()).unwrap() {
        EngineAnswer::Starting(starting) => starting,
        EngineAnswer::Ready(held) => panic!("the engine is out of date: {held:?}"),
    };
    let counts = || (activator.start_count(), activator.stop_count());
    let chat = SessionId::new("ses_chat").unwrap();
    let first = engine.request_blocking(window(1), prompt()).unwrap();
    let earlier = first.ports().generation;
    assert_eq!(engine.send(first, &submission(&chat), None).admission, PromptAdmission::Admitted);
    assert_eq!(engine.running_turns(), std::slice::from_ref(&chat));

    activator.change_access();
    engine.refresh_models();
    let waiting = ask(2);
    let withdrawn = ask(3);
    let fence = EpochFence { account_epoch: AccountEpoch::new(1), engine_generation: earlier, workspace_id: None };
    engine.reply_once(&ApprovalRequestId::new("per_1").unwrap(), &fence).unwrap();
    engine.probe_admitted(&chat, &MessageId::new("msg_1").unwrap());
    let stop = EngineControl::Interrupt { session: chat.clone(), turn: None };
    assert_eq!(engine.control(&stop), Ok(()));
    assert!(matches!(engine.poll(&waiting), EnginePoll::Starting), "the turn of the other window still runs");
    // What only reads, or waits on a thread the end of the turn may need, does not wait for that end.
    let read = engine.request_blocking(window(1), EngineDemand::user("conversation.open")).unwrap();
    assert_eq!(read.ports().generation, earlier);
    engine.give_back(read);
    assert_eq!((counts(), engine.running_generation()), ((1, 0), Some(earlier)), "nothing took its engine");
    assert_eq!(engine.running_turns(), std::slice::from_ref(&chat));
    engine.cancel(&withdrawn);

    engine.turn_ended_in(&chat, earlier);
    let second = engine.wait(&waiting).unwrap();
    assert!(second.ports().generation > earlier);
    assert_eq!(counts(), (2, 1));
    assert!(matches!(engine.poll(&withdrawn), EnginePoll::Failed(AcquireError::Cancelled)));
    let third = engine.request_blocking(window(1), prompt()).unwrap();
    assert_eq!(third.ports().instance, second.ports().instance, "that one is up to date");
    [second, third].into_iter().for_each(|held| engine.give_back(held));

    // It changes again while an engine starts: nobody is given one that does not know.
    activator.change_access();
    let gate = activator.hold_starts();
    let starting = ask(2);
    gate.wait_entered(1);
    activator.change_access();
    gate.open();
    let fourth = engine.wait(&starting).unwrap();
    assert_eq!(counts(), (4, 3));
    assert_eq!(fourth.ports().generation, activator.starts.lock().unwrap()[3].generation);

    // The account changes while a prompt waits for the work of the engine: it goes to nobody.
    activator.change_access();
    let left = ask(3);
    engine.account_changed(AccountEpoch::new(2));
    assert!(matches!(engine.poll(&left), EnginePoll::Failed(_)));
    assert_eq!(engine.registry().shutdown_and_drain(Duration::from_secs(5)).owned_children_remaining, 0);
}

/// The runs of the automations are looked after through the engine they run on. A run that starts
/// meanwhile joins it: waiting for the end of the others would keep everybody from hearing of it. A
/// prompt of the user waits for the run, as for any other work of the engine they share.
#[test]
fn an_engine_of_scheduled_work_is_replaced_between_its_runs() {
    let activator = CountingEngine::managed();
    let engine = lazy(&activator);
    let scheduled = || EngineDemand::automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
    let run = SessionId::new("ses_run").unwrap();
    let first = engine.request_blocking(LeaseOwner::Application, scheduled()).unwrap();
    let earlier = first.ports().generation;
    assert!(engine.turn_started_in(&run, earlier));
    engine.give_back(first);

    activator.change_access();
    let EngineAnswer::Ready(joined) = engine.request(LeaseOwner::Application, scheduled()).unwrap() else {
        panic!("the run would never be looked after")
    };
    assert_eq!(joined.ports().generation, earlier);
    engine.give_back(joined);
    let EngineAnswer::Starting(prompt) = engine.request(window(1), EngineDemand::user("conversation.send")).unwrap()
    else {
        panic!("the prompt would call its model the earlier way")
    };
    assert!(matches!(engine.poll(&prompt), EnginePoll::Starting));
    assert_eq!((activator.stop_count(), engine.running_turns()), (0, vec![run.clone()]));

    engine.work_settled(&run);
    let next = engine.request_blocking(LeaseOwner::Application, scheduled()).unwrap();
    assert!(next.ports().generation > earlier);
    let sent = engine.wait(&prompt).unwrap();
    assert_eq!(sent.ports().instance, next.ports().instance);
    assert_eq!((activator.start_count(), activator.stop_count()), (2, 1));
    assert_eq!(engine.registry().shutdown_and_drain(Duration::from_secs(5)).owned_children_remaining, 0);
}

/// The user's own configuration was written by another program. A turn, of the user or of an automation, begins on
/// an engine that knows it, unless others still run on the one there is; whatever else asks takes no engine away.
#[test]
fn a_turn_begins_by_the_configuration_as_it_is_now_unless_the_engine_is_at_work() {
    let scheduled = || EngineDemand::automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
    for demand in [scheduled(), EngineDemand::user("conversation.send")] {
        let activator = CountingEngine::managed();
        let engine = lazy(&activator);
        let request = |demand| {
            let held = engine.request_blocking(window(1), demand).unwrap();
            let generation = held.ports().generation;
            engine.give_back(held);
            generation
        };
        let first = request(demand);
        let written = |is_written| activator.is_configured_anew.store(is_written, Ordering::SeqCst);
        written(true);
        assert_eq!(request(EngineDemand::user("conversation.open")), first, "nothing begins");
        let running = SessionId::new("ses_run").unwrap();
        assert!(engine.turn_started_in(&running, first));
        let EngineAnswer::Ready(joined) = engine.request(window(1), demand).unwrap() else {
            panic!("it waited for a turn that has nothing to do with it")
        };
        assert_eq!(joined.ports().generation, first);
        engine.give_back(joined);
        engine.work_settled(&running);
        engine.turn_ended_in(&running, first);
        let second = request(demand);
        assert!(second > first);
        // That one was started with it.
        written(false);
        assert_eq!((request(demand), activator.start_count(), activator.stop_count()), (second, 2, 1));
        assert_eq!(engine.registry().shutdown_and_drain(Duration::from_secs(5)).owned_children_remaining, 0);
    }
}

// ── a live application: its ticker, its links and its windows ──────────────────────────────

/// An automation that is due every hour from now on.
fn hourly_brief(outside: &Outside) -> AutomationTask {
    AutomationTask {
        id: AutomationId::new("brief").unwrap(),
        name: String::from("brief"),
        prompt: String::from("写一份晨报"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: outside.clock.now_utc(),
        next_due: None,
    }
}

/// RT-01, AC-11: the last window has closed and nothing draws. The ticker keeps the host going, so
/// what is due starts; shutting down ends its thread. Without it nobody would call the host again.
#[test]
fn a_due_schedule_starts_with_no_window_open_and_shutdown_ends_the_thread_behind_it() {
    let root = TempRoot::new("g7-ticker", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let host = outside.start(&root);
    let (window, rt) = open_drawn(&host, Surface::Automations);
    after_the_warm_up(&host, &outside);
    host.upsert_automation(hourly_brief(&outside)).unwrap();
    host.flush_background();
    drop(rt);
    host.close_window(window);
    assert!(host.open_windows().is_empty());
    assert!(!host.is_ticking(), "a host on a manual clock moves only when it is told to");

    let (tick, ticks) = mpsc::channel();
    host.start_background_schedule_ticker(Duration::from_millis(2), move || {
        tick.send(()).ok();
    })
    .unwrap();
    assert!(host.is_ticking());
    let starts = || outside.engine.start_count();
    ticks.recv_timeout(Duration::from_secs(10)).expect("the ticker never ticked");
    host.run_due_work();
    assert_eq!(starts(), 0, "nothing is due yet");

    outside.clock.advance_millis(3_600_000);
    let deadline = Instant::now() + Duration::from_secs(30);
    while starts() == 0 {
        assert!(Instant::now() < deadline, "the due slot never started");
        ticks.recv_timeout(Duration::from_secs(30)).expect("the ticker stopped by itself");
        host.run_due_work();
    }

    assert_eq!(host.shutdown(Duration::from_secs(10)).owned_children_remaining, 0);
    assert!(!host.is_ticking());
    while ticks.try_recv().is_ok() {}
    // The sending end lives on that thread and nowhere else.
    assert_eq!(ticks.try_recv(), Err(TryRecvError::Disconnected), "the thread is only silent, not gone");
}

/// What the operating system calls in a running application, and the application without a window.
struct Live {
    link: fn(&mut WindowShell, &str, &mut Tx),
    data_root: String,
    closed: fn(&mut WindowShell, &mut Tx),
    rt: Runtime<WindowShell>,
}

impl Live {
    /// The first window of `host` on `root`, as `launch` runs it.
    fn start(host: &DesktopHost, root: &TempRoot, surface: Surface) -> (WindowId, Live) {
        let data_root = root.path.to_str().unwrap().to_owned();
        let shell = host.open_window(surface);
        let window = shell.window();
        let app = shell.app("Code Puppy (test)");
        let link = app.on_open_url.expect("no link reaches the running application");
        let closed = app.on_close.expect("the host never hears that a window has gone");
        let mut rt = app.headless_runtime(VIEWPORT, Env::new(false, 2.0));
        rt.frame(0.0);
        (window, Live { link, data_root, closed, rt })
    }

    fn link(&mut self, link: &str) {
        let arrive = self.link;
        self.rt.update(|shell, tx| arrive(shell, link, tx));
    }

    /// Another process is started on the same data root, and ends once this one took its launch.
    fn launch(&mut self, workspace: Option<&Path>, deep_links: &[&str]) {
        let options = LaunchOptions {
            workspace: workspace.map(Path::to_owned),
            deep_links: deep_links.iter().map(|link| (*link).to_owned()).collect(),
            ..window_options(&self.data_root)
        };
        std::thread::scope(|scope| {
            let started = scope.spawn(|| claim_data_root(&options).unwrap());
            while !started.is_finished() {
                self.rt.frame(0.1);
                std::thread::sleep(Duration::from_millis(1));
            }
            let claim = started.join().unwrap();
            assert!(matches!(claim, InstanceClaim::HandedOver), "a later launch is lost: {claim:?}");
        });
    }
}

/// A launch that opens a window on `data_root` and asks for nothing.
fn window_options(data_root: &str) -> LaunchOptions {
    LaunchOptions {
        mode: LaunchMode::Window,
        data_root: Some(PathBuf::from(data_root)),
        workspace: None,
        deep_links: Vec::new(),
    }
}

/// ADR-017#callback: the browser hands the sign-in back to an application that runs already, and any
/// other link lands the same way. None waits for the next start, and a refused one changes nothing.
#[test]
fn a_link_reaches_the_running_application_and_lands_without_a_restart() {
    let root = TempRoot::new("g7-links", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let host = outside.start(&root);
    let (window, mut live) = Live::start(&host, &root, Surface::Models);
    assert!(host.is_ticking(), "a live application keeps itself going");
    host.flush_background();
    live.rt.frame(0.1);
    assert!(!host.is_stale(window));

    live.link("codepuppy://settings?section=memory");
    assert_eq!(host.window(window).unwrap().surface, Surface::Settings);
    assert_eq!(host.settings_section(window), Some(SettingsSectionTab::Memory));
    assert!(host.is_stale(window), "the window draws what the link opened");

    host.account_action(window, feature_account::FeatureAction::SignIn(feature_account::AccountEditionChoice::Intl))
        .unwrap();
    poll_until(&host, "the authorize page", |_| !outside.browser.opened().is_empty());
    outside.http.answer(200, &token_response("acct_hot"));
    let callback = callback_link(&outside, "code-1");
    live.link(&callback);
    poll_until(&host, "the sign-in", |host| published_account(host).as_deref() == Some("acct_hot"));
    assert_eq!(host.job_error(window), None);

    // A callback nobody waits for: the window says so and the account stays.
    live.link(&callback);
    host.flush_background();
    assert!(host.job_error(window).is_some(), "the refusal is not swallowed");
    assert_eq!(account_of(&host).as_deref(), Some("acct_hot"));

    // Started again with a link.
    live.launch(None, &["codepuppy://settings?section=account"]);
    assert_eq!(host.open_windows().len(), 1, "a link opens no second window");
    host.shutdown(Duration::from_secs(10));
    assert!(!host.is_ticking());
}

/// AC-02, E4: a window more is one command, runs on the same host and lives and closes by itself.
#[test]
fn another_window_shares_the_host_and_either_may_close() {
    let root = TempRoot::new("g7-windows", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let host = outside.start(&root);
    let (first, mut live) = Live::start(&host, &root, Surface::Conversation);
    host.run_command(first, Command::ThemeToggle).unwrap();
    live.rt.key(KeyEvent { key: Key::Command('n'), mods: Mods::CMD.union(Mods::SHIFT) });
    live.rt.frame(0.1);
    let others = |host: &DesktopHost| {
        host.open_windows().into_iter().filter(|shell| shell.window() != first).collect::<Vec<WindowShell>>()
    };
    assert_eq!(others(&host).len(), 1, "one press opens one window");
    let shell = others(&host).remove(0);
    let second = shell.window();
    assert_eq!(host.window(second).unwrap().surface, Surface::Conversation, "it begins at home");
    assert!(host.window(first).unwrap().theme.is_some());
    assert_eq!(host.window(second).unwrap().theme, None, "the switch was of the first window only");
    let mut rt = shell.headless(VIEWPORT, Env::new(false, 2.0));
    rt.frame(0.0);
    host.flush_background();
    assert_eq!(host.chat(first).unwrap().workspace, host.chat(second).unwrap().workspace);
    host.conversation_action(second, feature_conversation::FeatureAction::EditDraft(String::from("另一个窗口")))
        .unwrap();
    assert_eq!((host.draft(first).as_str(), host.draft(second).as_str()), ("", "另一个窗口"));

    // Started again for another folder, the application opens it in a window of its own.
    let folder = TempRoot::new("g7-windows-folder", BuildChannel::Dev);
    std::fs::create_dir_all(&folder.path).unwrap();
    let path = std::fs::canonicalize(&folder.path).unwrap();
    live.launch(Some(&path), &[]);
    let third = others(&host).last().unwrap().window();
    assert_ne!(third, second);
    let mut other = host.open_windows().pop().unwrap().headless(VIEWPORT, Env::new(false, 2.0));
    other.frame(0.0);
    host.flush_background();
    assert_eq!(host.chat(third).unwrap().directory.as_str(), path.to_str().unwrap());
    assert_ne!(host.chat(third).unwrap().workspace, host.chat(first).unwrap().workspace);

    // The user closes the only window that could be shown: macOS keeps it for the Dock.
    let kept = host_target() == HostTarget::MacOs;
    assert_eq!(live.rt.request_close() == CloseResponse::Defer, kept);
    assert_eq!(host.window(first).is_some(), kept);
    let closed = live.closed;
    live.rt.update(closed);
    assert_eq!(host.window(first), None, "the host forgets a window that has gone");
    assert_eq!(host.run_command(first, Command::WindowNew), Err(HostError::UnknownWindow));
    assert_eq!(host.draft(second), "另一个窗口", "closing one takes nothing from another");
    assert_eq!(host.shutdown(Duration::from_secs(10)).owned_children_remaining, 0);
}

// ── one process per data root ───────────────────────────────────────────────────────────────

/// Another way to the directory at `path`, through a link beside it where the system has them.
fn linked_beside(path: &Path) -> TempRoot {
    let link = TempRoot::new("g7-one-process-link", BuildChannel::Dev);
    #[cfg(unix)]
    std::os::unix::fs::symlink(path, &link.path).unwrap();
    if !link.path.exists() { TempRoot::borrowed(path.to_owned(), BuildChannel::Dev) } else { link }
}

/// AC-06: a data root has one process, whichever way its path is written. The real program, opened again
/// with a link, brings that link to the process that runs and ends well; it opens no second host.
#[test]
fn a_second_launch_reaches_the_first_however_the_data_root_is_spelled() {
    let root = TempRoot::new("g7-one-process", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let host = outside.start(&root);
    let plain = root.path.to_str().unwrap().to_owned();
    let (window, mut live) = Live::start(&host, &root, Surface::Models);
    let link = linked_beside(&root.path);
    let spellings = [
        (format!("{plain}/"), "diagnostics", SettingsSectionTab::Diagnostics),
        (link.path.to_str().unwrap().to_owned(), "notifications", SettingsSectionTab::Notifications),
        (plain.clone(), "memory", SettingsSectionTab::Memory),
    ];
    let program = Path::new(env!("CARGO_BIN_EXE_codepuppy-desktop"));
    for (spelled, section, shown) in spellings {
        let mut second = open_application(program, &spelled, &[&format!("codepuppy://settings?section={section}")]);
        let ended = second.ended(ENDS_WITHIN, || {
            live.rt.frame(0.1);
        });
        let handed_over = ended.is_some_and(|status| status.success());
        assert!(handed_over, "{spelled} opened a second host beside the one of {plain}: {ended:?}");
        assert_eq!(host.window(window).unwrap().surface, Surface::Settings, "{spelled}");
        assert_eq!(host.settings_section(window), Some(shown), "{spelled}: the link is with the first process");
    }
    assert_eq!(host.open_windows().len(), 1);
    assert_eq!(host.shutdown(Duration::from_secs(10)).owned_children_remaining, 0);
}

/// Tells this test binary, by a data root, to be the first process of it.
const PLAYS_FIRST: &str = "CODEPUPPY_G7_PLAYS_FIRST";

/// What that process says once it runs.
const RUNS: &str = "the first process runs";

/// AC-06, G10: macOS keeps a package to one process only when it is opened through the Finder. A program
/// started right in `Contents/MacOS` hands over all the same.
#[test]
fn a_second_launch_inside_an_application_folder_reaches_the_first() {
    if let Ok(data_root) = std::env::var(PLAYS_FIRST) {
        return play_first(&data_root);
    }
    let folder = TempRoot::new("g7-application", BuildChannel::Dev);
    let programs = folder.path.join("Fake.app/Contents/MacOS");
    std::fs::create_dir_all(&programs).unwrap();
    let placed = |built: &Path| {
        let program = programs.join(built.file_name().unwrap());
        std::fs::copy(built, &program).unwrap();
        program
    };
    let launcher = placed(&std::env::current_exe().unwrap());
    let program = placed(Path::new(env!("CARGO_BIN_EXE_codepuppy-desktop")));
    let data_root = folder.path.join("cp").to_str().unwrap().to_owned();

    let mut first = Program::new(launcher);
    first.args(["a_second_launch_inside_an_application_folder_reaches_the_first", "--exact", "--nocapture"]);
    first.env(PLAYS_FIRST, &data_root).stdin(Stdio::null()).stdout(Stdio::piped());
    let mut first = Started(first.spawn().unwrap());
    // Read to the end of the test: a process nobody listens to fails to say how it went.
    let said = std::io::BufReader::new(first.0.stdout.take().unwrap());
    let mut said = std::io::BufRead::lines(said).map_while(Result::ok);
    assert!(said.any(|line| line.contains(RUNS)), "the first process did not start");

    let mut second = open_application(&program, &data_root, &["codepuppy://settings?section=memory"]);
    let ended = second.ended(ENDS_WITHIN, || {});
    assert!(ended.is_some_and(|status| status.success()), "the second launch opened a second host: {ended:?}");
    let ended = first.ended(ENDS_WITHIN, || {});
    assert!(ended.is_some_and(|status| status.success()), "the first process never got the link: {ended:?}");
}

/// The first process of `data_root`: it runs until a link opened the memory settings.
fn play_first(data_root: &str) {
    let root = TempRoot::borrowed(PathBuf::from(data_root), BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let host = outside.start(&root);
    let (window, mut live) = Live::start(&host, &root, Surface::Models);
    println!("{RUNS}");
    let deadline = Instant::now() + ENDS_WITHIN * 2;
    while host.settings_section(window) != Some(SettingsSectionTab::Memory) {
        assert!(Instant::now() < deadline, "no link arrived");
        live.rt.frame(0.1);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(host.window(window).unwrap().surface, Surface::Settings);
    assert_eq!(host.open_windows().len(), 1);
    assert_eq!(host.shutdown(Duration::from_secs(10)).owned_children_remaining, 0);
}

/// A launch that arrives while the application quits is not lost with it, and no second host runs beside the
/// one that ends: the launch waits until that process has gone, and is the first one then.
#[test]
fn a_launch_during_quitting_waits_for_its_end() {
    let root = TempRoot::new("g7-quits", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    let host = outside.start(&root);
    let (_, live) = Live::start(&host, &root, Surface::Models);
    let launch = HandedLaunch { workspace: None, deep_links: vec![String::from("codepuppy://settings")] };
    let soon = Duration::from_millis(100);
    let still_waits = |claim: InstanceClaim, why: &str| match claim {
        InstanceClaim::Unanswered(pending) => pending,
        other => panic!("{why}: {other:?}"),
    };
    // Nothing draws, so nothing acts on it yet.
    let pending = claim_instance(&root.path, &launch, soon).unwrap();
    let pending = still_waits(pending, "the running application only has the launch");
    assert_eq!(host.shutdown(Duration::from_secs(10)).owned_children_remaining, 0);
    let pending = still_waits(pending.go_on(soon).unwrap(), "a second host beside the one that ends");
    drop((live, host));
    assert!(matches!(pending.go_on(ENDS_WITHIN).unwrap(), InstanceClaim::First(_)));
}

#[test]
fn quitting_stops_everything_of_ours_and_only_leaves_what_someone_else_runs() {
    let bench = bench();
    let external = engine_of(1, ServerOwner::External);
    let mut held = Vec::new();
    for key in [engine(1), any_key(ResourceKind::Service), any_key(ResourceKind::Container), external.clone()] {
        held.push(bench.ready(&key, window(1)));
    }
    // One start is still on its way.
    let starting = bench.waits(&any_key(ResourceKind::Plugin), window(2));

    let report = std::thread::scope(|scope| {
        let quitting = scope.spawn(|| bench.registry.shutdown_and_drain(Duration::from_secs(5)));
        let refused = loop {
            match bench.registry.poll(starting) {
                WaiterPoll::Pending => std::thread::yield_now(),
                decided => break decided,
            }
        };
        assert_eq!(refused, WaiterPoll::Failed(AcquireError::ShuttingDown), "nobody waits for an end that is near");
        while !quitting.is_finished() {
            bench.steps.run_all();
            std::thread::yield_now();
        }
        quitting.join().unwrap()
    });
    assert_eq!((report.stopped, report.disconnected), (4, 1));
    assert_eq!((report.waiters_refused, report.owned_children_remaining), (1, 0));
    assert_eq!(bench.adapter.releases(), 4, "three that ran and the one that was starting");
    assert_eq!(bench.adapter.disconnects(), 1);
    let alive = bench.adapter.alive.lock().unwrap()[&external].len();
    assert_eq!(alive, 1, "the engine someone else runs was never stopped");
    assert_eq!(bench.ask(&engine(1), window(1)).unwrap_err(), AcquireError::ShuttingDown);
    let used = [ResourceKind::Engine, ResourceKind::Service, ResourceKind::Container, ResourceKind::Plugin];
    let seen = Seen::of(bench.registry.diagnostics(), &used).with_adapter(&bench.adapter);
    assert_eq!(seen.report().verify(), Ok(()));
}

// ── the baselines ───────────────────────────────────────────────────────────────────────────

#[test]
fn every_listed_transition_is_taken_and_no_other() {
    let bench = bench();
    let taken = || bench.registry.diagnostics().transitions();
    let key = engine(1);

    // Dormant → Starting → Ready → Stopping → Dormant, with a second and a third user.
    let first = bench.waits(&key, window(1));
    let second = bench.waits(&key, window(2));
    assert!(bench.registry.cancel_waiter(second));
    bench.steps.run_all();
    let leased = bench.leased(first);
    let Acquisition::Ready(third) = bench.ask(&key, window(3)).unwrap() else { panic!("it is ready") };
    bench.registry.release(&key, &third.lease).unwrap();
    bench.registry.release(&key, &leased.lease).unwrap();
    bench.idle(ResourceKind::Engine);
    let impatient = bench.waits(&key, window(1));
    assert!(bench.registry.cancel_waiter(impatient));
    bench.steps.run_all();
    assert_eq!(bench.state(&key), RuntimeState::Dormant);

    // The only waiter leaves; the start returns late.
    let only = bench.waits(&key, window(1));
    assert!(bench.registry.cancel_waiter(only));
    bench.steps.run_all();

    // A start that fails; one of its waiters withdraws before reading the answer.
    *bench.adapter.fail_next.lock().unwrap() = Some(StartFailure::clean("engine-exited"));
    let failed = bench.waits(&key, window(1));
    bench.steps.run_all();
    assert_eq!(bench.state(&key), RuntimeState::Degraded);
    assert!(bench.registry.cancel_waiter(failed));

    // The next request reconciles it and starts again. It breaks while it is held.
    let held = bench.ready(&key, window(1));
    bench.registry.report_fault(&key, held.lease.generation).unwrap();
    bench.registry.release(&key, &held.lease).unwrap();
    bench.adapter.unconfirmed.store(true, Ordering::SeqCst);
    bench.registry.tick();
    bench.steps.run_all();
    assert_eq!(bench.state(&key), RuntimeState::Degraded, "a stop that failed is not an end");
    bench.adapter.unconfirmed.store(false, Ordering::SeqCst);
    assert!(bench.registry.drain(&key));
    bench.clock.advance_millis(ReapPolicy::for_kind(ResourceKind::Engine).stop_within_ms);
    bench.registry.tick();
    assert_eq!(bench.state(&key), RuntimeState::Degraded, "nor is one that takes too long");
    bench.steps.run_all();
    assert_eq!(bench.state(&key), RuntimeState::Dormant);

    // The account changes under a start, and then under a held instance.
    bench.waits(&key, window(1));
    bench.registry.invalidate(&FenceChange::Account(AccountEpoch::new(2)));
    bench.steps.run_all();
    let key = engine(2);
    let held = bench.ready(&key, window(1));
    bench.registry.invalidate(&FenceChange::Account(AccountEpoch::new(3)));
    bench.registry.release(&key, &held.lease).unwrap();
    bench.steps.run_all();

    let listed = baseline(TRANSITIONS);
    let field = |row: &Value, name: &str| row[name].as_str().unwrap().to_owned();
    let listed: BTreeSet<[String; 4]> = listed["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| [field(row, "from"), field(row, "event"), field(row, "to"), field(row, "guard")])
        .collect();
    let taken: BTreeSet<[String; 4]> =
        taken().into_iter().map(|step| [step.from, step.event, step.to, step.guard].map(str::to_owned)).collect();
    assert_eq!(listed.len(), 24);
    assert_eq!(taken, listed);
    assert_eq!((bench.adapter.owned_children(), bench.adapter.duplicates(&ResourceKind::ALL)), (0, 0));
}

#[test]
fn each_resource_kind_is_shared_scoped_and_released_as_listed() {
    let listed = baseline(RESOURCES);
    let listed = listed["resources"].as_object().unwrap();
    let names: BTreeSet<&str> = ResourceKind::ALL.iter().map(|kind| kind.name()).collect();
    assert_eq!(names, listed.keys().map(String::as_str).collect(), "every listed kind and no other");
    assert_eq!(names.len(), 15);

    for kind in ResourceKind::ALL {
        let row = &listed[kind.name()];
        assert_eq!(row["shared"], Value::Bool(kind.is_shared()), "{kind:?}");
        let camel_case = |field: &ScopeField| {
            let name = format!("{field:?}");
            name[..1].to_lowercase() + &name[1..]
        };
        let scope: Vec<String> = kind.scope().iter().map(camel_case).collect();
        assert_eq!(scope, texts(&row["scope"]), "{kind:?}");

        let bench = bench();
        let key = any_key(kind);
        let held = bench.ready(&key, window(1));
        if kind.is_shared() {
            let Acquisition::Ready(joined) = bench.ask(&key, window(2)).unwrap() else { panic!("{kind:?} is ready") };
            assert_eq!(joined.handle, held.handle);
            bench.registry.release(&key, &joined.lease).unwrap();
        } else {
            assert_eq!(bench.ask(&key, window(2)).unwrap_err(), AcquireError::NotShareable(kind));
        }
        bench.registry.release(&key, &held.lease).unwrap();
        bench.idle(kind);
        bench.steps.run_all();
        let policy = ReapPolicy::for_kind(kind);
        if policy.idle == IdleLimit::OnlyWithItsScope {
            assert_eq!(bench.state(&key), RuntimeState::Ready, "{kind:?} ends with its scope, not with idleness");
            std::thread::scope(|scope| {
                let quitting = scope.spawn(|| bench.registry.shutdown_and_drain(Duration::from_secs(5)));
                while !quitting.is_finished() {
                    bench.steps.run_all();
                    std::thread::yield_now();
                }
            });
        }
        assert_eq!(bench.state(&key), RuntimeState::Dormant, "{kind:?}");
        assert_eq!((bench.adapter.started(kind), bench.adapter.releases()), (1, 1), "{kind:?}");
        let seen = Seen::of(bench.registry.diagnostics(), &[kind]).with_adapter(&bench.adapter);
        assert_eq!(seen.report().verify(), Ok(()), "{kind:?}");
    }
}

// ── 6. a defective run is refused ───────────────────────────────────────────────────────────

/// The invariants of `runtime-benchmarks.json` `zeroPerRun`.
const ZERO_PER_RUN: [(ZeroPerRun, &str); 13] = [
    (ZeroPerRun::UnusedPluginBlockingLoads, "unusedPluginBlockingLoads"),
    (ZeroPerRun::UnusedPluginProcesses, "unusedPluginProcesses"),
    (ZeroPerRun::UnusedConnections, "unusedConnections"),
    (ZeroPerRun::UnusedOfficeProcesses, "unusedOfficeProcesses"),
    (ZeroPerRun::UnusedMediaProcesses, "unusedMediaProcesses"),
    (ZeroPerRun::UnusedDockerProcesses, "unusedDockerProcesses"),
    (ZeroPerRun::DuplicateSharedStarts, "duplicateSharedStarts"),
    (ZeroPerRun::DuplicateSharedConnections, "duplicateSharedConnections"),
    (ZeroPerRun::FullManifestScansPerSend, "fullManifestScansPerSend"),
    (ZeroPerRun::UiSyncNetwork, "uiSyncNetwork"),
    (ZeroPerRun::UiBlockingIo, "uiBlockingIO"),
    (ZeroPerRun::IdleAuthorizationLoss, "idleAuthorizationLoss"),
    (ZeroPerRun::OwnedChildrenAfterExit, "ownedChildrenAfterExit"),
];

/// The names a refused report gives, in the listed order.
fn broken(seen: &Seen) -> Vec<&'static str> {
    let refusal = seen.report().verify().unwrap_err();
    let names: Vec<&str> = refusal.broken.iter().map(|invariant| invariant.name()).collect();
    assert!(names.iter().all(|name| refusal.to_string().contains(name)), "{refusal}");
    names
}

#[test]
fn every_zero_per_run_invariant_is_refused_by_its_name_when_broken_or_not_measured() {
    let listed = baseline(BENCHMARKS);
    assert_eq!(ZERO_PER_RUN.map(|(_, name)| name).to_vec(), texts(&listed["zeroPerRun"]));
    let report = |skipped: Option<ZeroPerRun>| {
        ZERO_PER_RUN
            .iter()
            .filter(|(invariant, _)| Some(*invariant) != skipped)
            .fold(RuntimeInvariantReport::default(), |report, (invariant, _)| report.count(*invariant, 0))
    };
    assert_eq!(report(None).verify(), Ok(()));
    for (invariant, name) in ZERO_PER_RUN {
        let refusal = report(None).count(invariant, 1).verify().unwrap_err();
        assert_eq!((refusal.broken.as_slice(), refusal.unmeasured.len()), ([invariant].as_slice(), 0));
        assert!(refusal.to_string().contains(name), "{refusal}");
        let refusal = report(Some(invariant)).verify().unwrap_err();
        assert_eq!(refusal.unmeasured, [invariant], "a count nobody took is not a zero");
    }
}

#[test]
fn a_run_with_a_second_owner_of_shared_resources_is_refused() {
    // Two registries over one adapter: what a second composition root would be.
    let bench = bench();
    let second = registry_over(&bench.clock, &bench.steps, &bench.adapter);
    for key in [engine(1), any_key(ResourceKind::Connection)] {
        for registry in [&bench.registry, &second] {
            let request = AcquireRequest { key: key.clone(), owner: window(1), activation: asked(), wait_ms: WAIT_MS };
            assert!(matches!(registry.acquire(request), Ok(Acquisition::Waiting(_))));
        }
    }
    bench.steps.run_all();
    let used = [ResourceKind::Engine, ResourceKind::Connection];
    let seen = Seen::of(bench.registry.diagnostics(), &used).with_adapter(&bench.adapter);
    let children = "ownedChildrenAfterExit";
    assert_eq!(broken(&seen), ["duplicateSharedStarts", "duplicateSharedConnections", children]);
}

#[test]
fn a_run_whose_send_reads_every_manifest_is_refused() {
    let root = TempRoot::new("g7-scan", BuildChannel::Dev);
    let outside = Outside::new(CountingEngine::managed());
    outside.engine.registers(&[(BYOK, "deepseek-chat")]);
    let host = outside.start(&root);
    let (window, _rt) = open_drawn(&host, Surface::Models);
    save_own_key(&host);
    host.models_action(window, ModelsAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();
    install_with_skills(&host, &root.compose().layout, &install(&definition("kit"), false, false));
    // What a change of the packages costs, between the press and the end of the send.
    let scans = host.manifest_scans();
    press_send(&host, window, "work");
    host.install_package(&install(&definition("other"), false, false)).unwrap();
    host.flush_background();
    let seen = Seen { scans_in_sends: host.manifest_scans() - scans, ..Seen::default() };
    assert_eq!((seen.scans_in_sends, broken(&seen)), (2, vec!["fullManifestScansPerSend"]));
    assert_eq!(host.shutdown(Duration::from_secs(5)).owned_children_remaining, 0);
}

#[test]
fn a_run_that_forgets_an_authorization_or_leaves_a_child_is_refused() {
    let bench = bench();
    let key = engine(1);
    let facts = |authorization| CapabilityFacts {
        installation: InstallationState::Installed,
        activation: ActivationState::Enabled,
        authorization,
        committed_digest: None,
        loaded_digest: None,
    };
    bench.registry.describe(&key, facts(AuthorizationState::Authorized));
    let held = bench.ready(&key, window(1));
    bench.registry.release(&key, &held.lease).unwrap();
    // This driver cannot confirm a stop, and its owner takes the stop for a withdrawn grant.
    bench.adapter.unconfirmed.store(true, Ordering::SeqCst);
    bench.idle(ResourceKind::Engine);
    bench.registry.describe(&key, facts(AuthorizationState::Required));
    bench.steps.run_all();
    let ended = bench.registry.shutdown_and_drain(Duration::ZERO);
    assert_eq!(ended.owned_children_remaining, 1);
    let kept = bench.registry.view(&key).unwrap().capability.authorization == AuthorizationState::Authorized;
    let seen = Seen {
        lost_authorizations: u64::from(!kept),
        ..Seen::of(bench.registry.diagnostics(), &[ResourceKind::Engine]).with_adapter(&bench.adapter)
    };
    assert_eq!(broken(&seen), ["idleAuthorizationLoss", "ownedChildrenAfterExit"]);
}

#[test]
fn a_run_that_starts_what_nobody_uses_or_blocks_the_frame_thread_is_refused() {
    let bench = bench();
    let diagnostics = bench.registry.diagnostics();
    diagnostics.enter_phase(StartupPhase::L2);
    // The first frame starts one of each optional kind, used or not.
    let eager = because(ActivationPolicy::AfterFirstFrame, ActivationReason::FirstFrameReady);
    let kinds = [ResourceKind::Plugin, ResourceKind::Connection, ResourceKind::Document, ResourceKind::Job];
    for kind in kinds.into_iter().chain([ResourceKind::Container]) {
        bench.registry.prewarm(any_key(kind), &eager).unwrap();
    }
    assert_eq!(diagnostics.unintended_activations(), 5, "the diagnostics say so themselves");
    diagnostics.frame().watch_current_thread();
    diagnostics.frame().note_network();
    diagnostics.frame().note_blocking();
    let seen = Seen::of(diagnostics, &[]);
    let listed: Vec<&str> = ZERO_PER_RUN[..6].iter().map(|(_, name)| *name).collect();
    assert_eq!(broken(&seen), [listed, vec!["uiSyncNetwork", "uiBlockingIO"]].concat());
}
