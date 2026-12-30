use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::AtomicUsize;

use codepuppy_contracts::entities::{ContentDigest, RequestId, WindowId};
use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason, LifecycleScope};

use super::*;

/// Queues the work until the test runs it, so every interleaving is the test's own choice.
#[derive(Default)]
struct StepExecutor {
    queue: Mutex<VecDeque<RuntimeWork>>,
    refuse: AtomicBool,
}

impl StepExecutor {
    fn run_one(&self) -> bool {
        let next = self.queue.lock().unwrap().pop_front();
        next.map(|work| work()).is_some()
    }

    fn run_all(&self) {
        while self.run_one() {}
    }
}

impl TaskExecutor for StepExecutor {
    fn execute(&self, _label: &'static str, work: RuntimeWork) -> Result<(), TaskSubmitError> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(TaskSubmitError::WorkerStopped);
        }
        self.queue.lock().unwrap().push_back(work);
        Ok(())
    }
}

#[derive(Default)]
struct Driver {
    started: AtomicUsize,
    stopped: AtomicUsize,
    disconnected: AtomicUsize,
    fail: Mutex<Option<StartFailure>>,
    unconfirmed: AtomicBool,
    outlived: AtomicBool,
}

impl ResourceDriver<usize> for Driver {
    fn start_instance(&self, _context: &StartContext) -> Result<usize, StartFailure> {
        if let Some(failure) = self.fail.lock().unwrap().take() {
            return Err(failure);
        }
        Ok(self.started.fetch_add(1, Ordering::SeqCst) + 1)
    }

    fn stop_instance(&self, _handle: &usize, _within_ms: u32) -> StopReport {
        if self.unconfirmed.load(Ordering::SeqCst) {
            return StopReport::Unconfirmed;
        }
        self.stopped.fetch_add(1, Ordering::SeqCst);
        if self.outlived.load(Ordering::SeqCst) { StopReport::Outlived } else { StopReport::Released }
    }

    fn disconnect_instance(&self, _handle: &usize) {
        self.disconnected.fetch_add(1, Ordering::SeqCst);
    }
}

struct Bench {
    registry: ResourceRegistry<usize>,
    clock: Arc<ManualClock>,
    executor: Arc<StepExecutor>,
    driver: Arc<Driver>,
}

fn bench() -> Bench {
    let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(0)));
    let executor = Arc::new(StepExecutor::default());
    let driver = Arc::new(Driver::default());
    let registry = ResourceRegistry::new(
        Arc::clone(&clock) as Arc<dyn ClockPort>,
        Arc::new(SequentialIdMint::default()),
        Arc::clone(&executor) as Arc<dyn TaskExecutor>,
        Arc::new(RuntimeDiagnostics::default()),
    );
    for kind in ResourceKind::ALL {
        registry.register_driver(kind, Arc::clone(&driver) as Arc<dyn ResourceDriver<usize>>);
    }
    Bench { registry, clock, executor, driver }
}

fn base() -> KeyBase {
    KeyBase::local(BuildChannel::Dev, DataRootKey::of_path(Path::new("/data/root")))
}

fn engine_key(epoch: u64) -> ResourceKey {
    let base = KeyBase { account_epoch: KeyPart::Known(AccountEpoch::new(epoch)), ..base() };
    ResourceKey::new(
        ResourceKind::Engine,
        base,
        &[(ScopeField::ServerId, "local"), (ScopeField::Projection, "interactive")],
    )
    .unwrap()
}

fn activation() -> ActivationRecord {
    ActivationRecord::new(
        ActivationPolicy::OnDemand,
        ActivationReason::UserAction,
        LifecycleScope::Application,
        RequestId::new("req-1").unwrap(),
        "engine",
    )
    .unwrap()
}

fn window(id: u64) -> LeaseOwner {
    LeaseOwner::Window { id: WindowId::new(id) }
}

fn request(key: &ResourceKey, owner: LeaseOwner) -> AcquireRequest {
    AcquireRequest { key: key.clone(), owner, activation: activation(), wait_ms: 1_000 }
}

impl Bench {
    fn waiting(&self, key: &ResourceKey, owner: LeaseOwner) -> WaiterId {
        match self.registry.acquire(request(key, owner)).unwrap() {
            Acquisition::Waiting(waiter) => waiter,
            Acquisition::Ready(leased) => panic!("the resource was already ready: {leased:?}"),
        }
    }

    fn leased(&self, waiter: WaiterId) -> Leased<usize> {
        match self.registry.poll(waiter) {
            WaiterPoll::Ready(leased) => leased,
            other => panic!("no lease: {other:?}"),
        }
    }

    fn state(&self, key: &ResourceKey) -> RuntimeState {
        self.registry.view(key).map_or(RuntimeState::Dormant, |view| view.state())
    }
}

#[test]
fn a_key_names_every_identifier_of_its_category_and_no_credential() {
    let missing = ResourceKey::new(ResourceKind::Engine, base(), &[(ScopeField::ServerId, "local")]);
    assert_eq!(missing, Err(KeyError::MissingScope { kind: ResourceKind::Engine, field: ScopeField::Projection }));
    let empty = ResourceKey::new(ResourceKind::Identity, base(), &[(ScopeField::AccountId, " ")]);
    assert_eq!(empty, Err(KeyError::MissingScope { kind: ResourceKind::Identity, field: ScopeField::AccountId }));
    let foreign = ResourceKey::new(ResourceKind::App, base(), &[(ScopeField::PageId, "p")]);
    assert_eq!(foreign, Err(KeyError::UnexpectedScope { kind: ResourceKind::App, field: ScopeField::PageId }));
    let scope = [(ScopeField::RunId, "run-1")];
    assert_eq!(ResourceKey::new(ResourceKind::Job, base(), &scope), Err(KeyError::MissingInstance(ResourceKind::Job)));
    assert!(ResourceKey::unshared(ResourceKind::Job, base(), &scope, "run-1").is_ok());
    assert_eq!(
        ResourceKey::unshared(ResourceKind::App, base(), &[], "one"),
        Err(KeyError::UnexpectedInstance(ResourceKind::App))
    );
    for endpoint in ["https://user:pw@host/", "https://host/?token=x", "https://host/#x"] {
        let base = KeyBase { endpoint: KeyPart::Known(endpoint.to_owned()), ..base() };
        assert_eq!(ResourceKey::new(ResourceKind::App, base, &[]), Err(KeyError::CredentialInEndpoint));
    }
}

#[test]
fn an_identity_that_does_not_apply_is_another_key_than_a_known_one() {
    let local = ResourceKey::new(ResourceKind::App, base(), &[]).unwrap();
    let bound = KeyBase { account_epoch: KeyPart::Known(AccountEpoch::new(0)), ..base() };
    assert_ne!(local, ResourceKey::new(ResourceKind::App, bound, &[]).unwrap());
    let workspace = WorkspaceId::new("ws-1").unwrap();
    assert_ne!(local, local.clone().in_workspace(workspace));
}

#[test]
fn a_debugged_key_keeps_identifiers_and_the_root_out() {
    let base = KeyBase { endpoint: KeyPart::Known(String::from("https://internal.example/base")), ..base() };
    let key = ResourceKey::new(ResourceKind::Identity, base, &[(ScopeField::AccountId, "acct-42")]).unwrap();
    let text = format!("{key:?}");
    assert!(!text.contains("acct-42") && !text.contains("internal.example") && !text.contains("/data/root"));
}

#[test]
fn a_failed_start_wakes_everyone_and_the_next_request_starts_again() {
    let bench = bench();
    let key = engine_key(1);
    *bench.driver.fail.lock().unwrap() = Some(StartFailure::clean("port-in-use"));
    let (a, b) = (bench.waiting(&key, window(1)), bench.waiting(&key, window(2)));
    bench.executor.run_all();
    for waiter in [a, b] {
        assert_eq!(
            bench.registry.poll(waiter),
            WaiterPoll::Failed(AcquireError::StartFailed(StartFailure::clean("port-in-use")))
        );
    }
    assert_eq!(bench.state(&key), RuntimeState::Degraded);
    assert!(bench.registry.is_dormant(ResourceKind::Engine), "nothing of it runs");
    let retry = bench.waiting(&key, window(1));
    assert!(!bench.registry.is_dormant(ResourceKind::Engine));
    bench.executor.run_all();
    assert_eq!(bench.leased(retry).handle, 1);
}

#[test]
fn a_failed_start_with_leftovers_blocks_a_new_one_until_its_owner_confirms() {
    let bench = bench();
    let key = engine_key(1);
    *bench.driver.fail.lock().unwrap() = Some(StartFailure::with_leftovers("half-open"));
    let waiter = bench.waiting(&key, window(1));
    bench.executor.run_all();
    assert!(matches!(bench.registry.poll(waiter), WaiterPoll::Failed(AcquireError::StartFailed(_))));
    assert_eq!(bench.registry.acquire(request(&key, window(1))).unwrap_err(), AcquireError::Quarantined);
    assert_eq!(bench.registry.confirm_released(&key, false), Err(TransitionError::UnconfirmedRelease));
    assert!(!bench.registry.is_dormant(ResourceKind::Engine), "what it left may still run");
    bench.registry.confirm_released(&key, true).unwrap();
    assert!(bench.registry.is_dormant(ResourceKind::Engine));
    let retry = bench.waiting(&key, window(1));
    bench.executor.run_all();
    assert_eq!(bench.leased(retry).handle, 1);
}

#[test]
fn an_unshared_instance_is_never_joined() {
    let bench = bench();
    let key = ResourceKey::unshared(ResourceKind::Job, base(), &[(ScopeField::RunId, "run-1")], "run-1").unwrap();
    let first = bench.waiting(&key, LeaseOwner::Application);
    let joined = bench.registry.acquire(request(&key, window(1)));
    assert_eq!(joined.unwrap_err(), AcquireError::NotShareable(ResourceKind::Job));
    bench.executor.run_all();
    let leased = bench.leased(first);
    bench.registry.release(&key, &leased.lease).unwrap();
    bench.executor.run_all();
    assert!(bench.registry.view(&key).is_none(), "a settled job leaves no slot behind");
    assert_eq!(bench.driver.stopped.load(Ordering::SeqCst), 1);
}

#[test]
fn a_waiter_times_out_on_its_own_and_the_last_one_takes_the_start_with_it() {
    let bench = bench();
    let key = engine_key(1);
    let short = bench.registry.acquire(AcquireRequest { wait_ms: 10, ..request(&key, window(1)) }).unwrap();
    let Acquisition::Waiting(short) = short else { panic!("nothing was ready") };
    let long = bench.waiting(&key, window(2));
    bench.clock.advance_millis(10);
    assert_eq!(bench.registry.poll(short), WaiterPoll::Failed(AcquireError::TimedOut));
    assert_eq!(bench.registry.poll(long), WaiterPoll::Pending);
    assert_eq!(bench.state(&key), RuntimeState::Starting);
    bench.clock.advance_millis(990);
    assert_eq!(bench.registry.poll(long), WaiterPoll::Failed(AcquireError::TimedOut));
    assert_eq!(bench.state(&key), RuntimeState::Stopping);
    bench.executor.run_all();
    assert_eq!(bench.state(&key), RuntimeState::Dormant);
    assert_eq!(bench.driver.stopped.load(Ordering::SeqCst), 1, "the late instance was disposed of");
}

#[test]
fn a_start_that_is_ended_is_waited_for_by_nobody_and_what_comes_of_it_is_stopped() {
    let bench = bench();
    let key = engine_key(1);
    let waiter = bench.waiting(&key, window(1));
    let generation = bench.registry.view(&key).unwrap().generation;
    assert!(!bench.registry.retire(&key, generation), "it is not ready");
    assert_eq!(bench.registry.poll(waiter), WaiterPoll::Pending);
    assert!(bench.registry.end_generation(&key, generation));
    assert_eq!(bench.registry.poll(waiter), WaiterPoll::Failed(AcquireError::Invalidated));
    assert_eq!(bench.state(&key), RuntimeState::Stopping);
    bench.executor.run_all();
    assert_eq!((bench.state(&key), bench.driver.stopped.load(Ordering::SeqCst)), (RuntimeState::Dormant, 1));

    let next = bench.waiting(&key, window(1));
    assert!(!bench.registry.end_generation(&key, generation), "it is another one");
    bench.executor.run_all();
    assert_eq!(bench.leased(next).handle, 2);
    assert!(
        bench.registry.end_generation(&key, bench.registry.view(&key).unwrap().generation),
        "also while it is used"
    );
    assert_eq!(bench.state(&key), RuntimeState::Stopping);
}

#[test]
fn each_blocker_keeps_a_released_instance_until_it_is_let_go() {
    let bench = bench();
    let key = engine_key(1);
    bench.registry.set_policy(
        ResourceKind::Engine,
        ReapPolicy { idle: super::super::idle_reaper::IdleLimit::AfterMillis(100), stop_within_ms: 1_000 },
    );
    let waiter = bench.waiting(&key, window(1));
    bench.executor.run_all();
    let leased = bench.leased(waiter);
    for blocker in [IdleBlocker::InFlight, IdleBlocker::Subscription, IdleBlocker::Recovery] {
        let guard = bench.registry.occupy(&key, leased.lease.generation, blocker).unwrap();
        if blocker == IdleBlocker::InFlight {
            bench.registry.release(&key, &leased.lease).unwrap();
        }
        bench.clock.advance_millis(500);
        bench.registry.tick();
        assert_eq!(bench.state(&key), RuntimeState::Ready, "{} holds it", blocker.name());
        assert!(!bench.registry.view(&key).unwrap().idle_timer);
        drop(guard);
        assert!(bench.registry.view(&key).unwrap().idle_timer);
    }
    assert!(bench.registry.occupy(&key, leased.lease.generation, IdleBlocker::Lease).is_none());
    bench.clock.advance_millis(100);
    bench.registry.tick();
    bench.executor.run_all();
    assert_eq!(bench.state(&key), RuntimeState::Dormant);
}

#[test]
fn an_idle_timer_of_an_older_generation_changes_nothing() {
    let bench = bench();
    let key = engine_key(1);
    let waiter = bench.waiting(&key, window(1));
    bench.executor.run_all();
    let leased = bench.leased(waiter);
    bench.registry.release(&key, &leased.lease).unwrap();
    let stale = LeaseGeneration::new(leased.lease.generation.get() + 1);
    assert_eq!(bench.registry.expire_idle(&key, stale), Err(TransitionError::StaleGeneration));
    // Someone took it again before the timer was acted on.
    let Acquisition::Ready(again) = bench.registry.acquire(request(&key, window(2))).unwrap() else {
        panic!("a ready instance answers at once")
    };
    assert_eq!(bench.registry.expire_idle(&key, again.lease.generation), Err(TransitionError::StaleGeneration));
    assert_eq!(bench.state(&key), RuntimeState::Ready);
}

#[test]
fn a_prewarmed_instance_has_no_lease_and_idles_out() {
    let bench = bench();
    let key = engine_key(1);
    bench.registry.prewarm(key.clone(), &activation()).unwrap();
    bench.registry.prewarm(key.clone(), &activation()).unwrap();
    bench.executor.run_all();
    let view = bench.registry.view(&key).unwrap();
    assert_eq!((view.state(), view.occupancy.leases, view.idle_timer), (RuntimeState::Ready, 0, true));
    assert_eq!(bench.driver.started.load(Ordering::SeqCst), 1);
}

#[test]
fn a_waiter_that_joined_a_prewarm_may_leave_without_ending_it() {
    let bench = bench();
    let key = engine_key(1);
    bench.registry.prewarm(key.clone(), &activation()).unwrap();
    let waiter = bench.waiting(&key, window(1));
    assert!(bench.registry.cancel_waiter(waiter));
    assert_eq!(bench.state(&key), RuntimeState::Starting, "the prewarm still wants it");
    bench.executor.run_all();
    assert_eq!(bench.state(&key), RuntimeState::Ready);
}

#[test]
fn a_broken_instance_is_stopped_before_a_new_one_starts() {
    let bench = bench();
    let key = engine_key(1);
    let waiter = bench.waiting(&key, window(1));
    bench.executor.run_all();
    let old = bench.leased(waiter);
    bench.registry.report_fault(&key, old.lease.generation).unwrap();
    let next = bench.waiting(&key, window(1));
    assert_eq!(bench.state(&key), RuntimeState::Stopping);
    assert_eq!(bench.driver.started.load(Ordering::SeqCst), 1, "nothing starts beside the old one");
    bench.executor.run_all();
    let new = bench.leased(next);
    assert!(new.lease.generation > old.lease.generation);
    assert_eq!(bench.registry.release(&key, &old.lease), Err(TransitionError::LeaseMismatch));
    assert_eq!(bench.registry.view(&key).unwrap().occupancy.leases, 1, "a stale lease releases nothing");
}

#[test]
fn a_stop_nobody_can_confirm_is_retried_by_the_next_request_and_never_overlapped() {
    let bench = bench();
    let key = engine_key(1);
    let waiter = bench.waiting(&key, window(1));
    bench.executor.run_all();
    let leased = bench.leased(waiter);
    bench.driver.unconfirmed.store(true, Ordering::SeqCst);
    bench.registry.report_fault(&key, leased.lease.generation).unwrap();
    let blocked = bench.waiting(&key, window(1));
    bench.executor.run_all();
    assert_eq!(bench.registry.poll(blocked), WaiterPoll::Failed(AcquireError::Quarantined));
    assert!(bench.registry.view(&key).unwrap().quarantined);
    assert_eq!(bench.driver.started.load(Ordering::SeqCst), 1);
    bench.driver.unconfirmed.store(false, Ordering::SeqCst);
    let retried = bench.waiting(&key, window(1));
    bench.executor.run_all();
    assert_eq!(bench.leased(retried).handle, 2);
}

#[test]
fn a_worker_that_cannot_start_fails_the_request_by_name() {
    let bench = bench();
    bench.executor.refuse.store(true, Ordering::SeqCst);
    let waiter = bench.waiting(&engine_key(1), window(1));
    assert_eq!(
        bench.registry.poll(waiter),
        WaiterPoll::Failed(AcquireError::StartFailed(StartFailure::clean("worker-unavailable")))
    );
}

#[test]
fn a_category_without_a_driver_is_refused_by_name() {
    let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(0)));
    let registry: ResourceRegistry<usize> = ResourceRegistry::new(
        clock,
        Arc::new(SequentialIdMint::default()),
        Arc::new(ThreadExecutor),
        Arc::new(RuntimeDiagnostics::default()),
    );
    let refused = registry.acquire(request(&engine_key(1), window(1)));
    assert_eq!(refused.unwrap_err(), AcquireError::NoDriver(ResourceKind::Engine));
    let spans = registry.diagnostics().spans();
    assert_eq!(spans[0].error_code.as_ref().map(DiagnosticLabel::as_str), Some("no-driver"));
}

#[test]
fn closing_one_window_releases_its_leases_and_requests_only() {
    let bench = bench();
    let key = engine_key(1);
    let (a, b) = (bench.waiting(&key, window(1)), bench.waiting(&key, window(2)));
    bench.executor.run_all();
    let kept = bench.leased(b);
    // Window 1 closes before it picked its lease up.
    bench.registry.release_owned_by(&window(1));
    assert_eq!(bench.registry.poll(a), WaiterPoll::Failed(AcquireError::Cancelled));
    let view = bench.registry.view(&key).unwrap();
    assert_eq!((view.state(), view.occupancy.leases), (RuntimeState::Ready, 1));
    bench.registry.release(&key, &kept.lease).unwrap();
}

#[test]
fn a_closed_workspace_may_be_opened_again_but_an_old_account_may_not() {
    let bench = bench();
    let workspace = WorkspaceId::new("ws-1").unwrap();
    let key = engine_key(1).in_workspace(workspace.clone());
    let waiter = bench.waiting(&key, window(1));
    assert_eq!(bench.registry.invalidate(&FenceChange::Workspace(workspace)), 1);
    assert_eq!(bench.registry.poll(waiter), WaiterPoll::Failed(AcquireError::Fenced));
    bench.executor.run_all();
    let again = bench.waiting(&key, window(1));
    bench.executor.run_all();
    bench.leased(again);
    bench.registry.invalidate(&FenceChange::Account(AccountEpoch::new(2)));
    bench.executor.run_all();
    assert_eq!(bench.registry.acquire(request(&key, window(1))).unwrap_err(), AcquireError::Fenced);
    assert!(bench.registry.view(&key).is_none());
    assert!(matches!(bench.registry.acquire(request(&engine_key(2), window(1))), Ok(Acquisition::Waiting(_))));
}

#[test]
fn reclaiming_keeps_what_the_owner_reported() {
    let bench = bench();
    let key = engine_key(1);
    let content = ContentDigest::new(Sha256Digest::hash_bytes(b"package"));
    let facts = CapabilityFacts {
        installation: InstallationState::Installed,
        activation: ActivationState::Enabled,
        authorization: AuthorizationState::Authorized,
        committed_digest: Some(content),
        loaded_digest: Some(content),
    };
    bench.registry.describe(&key, facts);
    let waiter = bench.waiting(&key, window(1));
    bench.executor.run_all();
    let leased = bench.leased(waiter);
    bench.registry.release(&key, &leased.lease).unwrap();
    bench.registry.expire_idle(&key, leased.lease.generation).unwrap();
    bench.executor.run_all();
    let capability = bench.registry.view(&key).unwrap().capability;
    assert_eq!(capability.runtime, RuntimeState::Dormant);
    assert_eq!((capability.authorization, capability.loaded_digest), (facts.authorization, facts.loaded_digest));
    assert!(!capability.pending_reload());
}

/// Red where an instance that is gone counts as all of it: what it set going would be cut off with the application, and
/// nobody would say so.
#[test]
fn what_outlives_its_instance_as_the_application_ends_is_named() {
    let (bench, key) = (bench(), engine_key(1));
    let waiter = bench.waiting(&key, window(1));
    bench.executor.run_all();
    bench.leased(waiter);
    bench.driver.outlived.store(true, Ordering::SeqCst);
    assert_eq!(bench.registry.shutdown_and_drain(Duration::ZERO).owned_children_remaining, 1);
    bench.executor.run_all();
    let report = bench.registry.shutdown_and_drain(Duration::ZERO);
    assert_eq!((report.stopped, report.owned_children_remaining, report.unconfirmed_work), (1, 0, 1));
}

#[test]
fn real_threads_share_one_start_and_shutdown_leaves_nothing_behind() {
    let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(0)));
    let driver = Arc::new(Driver::default());
    let registry: ResourceRegistry<usize> = ResourceRegistry::new(
        clock,
        Arc::new(SequentialIdMint::default()),
        Arc::new(ThreadExecutor),
        Arc::new(RuntimeDiagnostics::default()),
    );
    registry.register_driver(ResourceKind::Engine, Arc::clone(&driver) as Arc<dyn ResourceDriver<usize>>);
    let key = engine_key(1);
    let handles: Vec<usize> = std::thread::scope(|scope| {
        let asking: Vec<_> = (0..8)
            .map(|id| {
                let (registry, key) = (&registry, &key);
                scope.spawn(move || registry.acquire_blocking(request(key, window(id))).unwrap().handle)
            })
            .collect();
        asking.into_iter().map(|thread| thread.join().unwrap()).collect()
    });
    assert_eq!(handles, [1; 8]);
    let report = registry.shutdown_and_drain(Duration::from_secs(5));
    assert_eq!((report.stopped, report.owned_children_remaining), (1, 0));
    assert_eq!(registry.acquire(request(&key, window(1))).unwrap_err(), AcquireError::ShuttingDown);
}
