//! The runtime resource registry (ADR-059, ADR-060, design §4.9 RT-08..11, RX-02).
//!
//! One registry holds every on-demand resource of the process, one slot per [`ResourceKey`]. A slot
//! moves only through [`OrthogonalCapabilityState::step_runtime`], so an event the transition table
//! does not list changes nothing. The rules the registry adds on top:
//!
//! * **one start per shareable key**: the first request starts the resource, later ones wait for
//!   the same start, each under its own [`WaiterId`]; the start runs outside the registry's lock;
//! * **a lease per user**: every request that gets the resource gets its own [`ResourceLease`],
//!   and only that exact lease releases it;
//! * **no second instance**: a stopping instance is waited for within the request's own limit, and
//!   one whose stop is not confirmed is quarantined, so nothing is rebuilt beside it;
//! * **facts survive**: reclaiming an instance steps its runtime state alone. The authorization, the
//!   committed and the loaded digest of the slot stay as their owners reported them;
//! * **what this process did not start is only disconnected**, never stopped.
//!
//! The registry owns no business decision: a [`ResourceDriver`] starts and stops the resource, and
//! the caller proves with an [`ActivationRecord`] that some policy admits the start.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::{
    AccountEpoch, BuildChannel, EngineGeneration, EnginePurpose, ServerOwner, SessionId, WorkspaceId,
};
use codepuppy_contracts::ports::{ClockPort, IdMintPort, MonotonicInstant};
use codepuppy_contracts::primitives::{
    LeaseGeneration, LeaseId, LeaseOwner, ResourceLease, RevisionToken, Sha256Digest,
};
use codepuppy_contracts::runtime::{
    ActivationRecord, ActivationState, AuthorizationState, InstallationState, OrthogonalCapabilityState, RuntimeEvent,
    RuntimeState, TransitionError,
};
use codepuppy_ui::DiagnosticLabel;

use super::diagnostics::{CorrelationSpan, RuntimeDiagnostics, StopReason};
use super::idle_reaper::{IdleBlocker, IdleReaper, Occupancy, ReapPolicy, after_millis};
use super::task_supervisor::TaskSubmitError;

// ── keys ─────────────────────────────────────────────────────────────────────────────────────

/// The fifteen resource categories (`runtime-resources.json` `resources`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ResourceKind {
    App,
    Window,
    Database,
    Identity,
    Engine,
    Model,
    Http,
    Plugin,
    Service,
    Connection,
    Container,
    Terminal,
    Document,
    Job,
    Page,
}

impl ResourceKind {
    pub const ALL: [ResourceKind; 15] = [
        ResourceKind::App,
        ResourceKind::Window,
        ResourceKind::Database,
        ResourceKind::Identity,
        ResourceKind::Engine,
        ResourceKind::Model,
        ResourceKind::Http,
        ResourceKind::Plugin,
        ResourceKind::Service,
        ResourceKind::Connection,
        ResourceKind::Container,
        ResourceKind::Terminal,
        ResourceKind::Document,
        ResourceKind::Job,
        ResourceKind::Page,
    ];

    /// The category's name in `runtime-resources.json`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Window => "window",
            Self::Database => "database",
            Self::Identity => "identity",
            Self::Engine => "engine",
            Self::Model => "model",
            Self::Http => "http",
            Self::Plugin => "plugin",
            Self::Service => "service",
            Self::Connection => "connection",
            Self::Container => "container",
            Self::Terminal => "terminal",
            Self::Document => "document",
            Self::Job => "job",
            Self::Page => "page",
        }
    }

    /// Whether several users may share one instance.
    pub const fn is_shared(self) -> bool {
        !matches!(self, Self::Window | Self::Terminal | Self::Document | Self::Job | Self::Page)
    }

    /// The identifiers a key of this category must name besides the common ones.
    pub const fn scope(self) -> &'static [ScopeField] {
        use ScopeField as F;
        match self {
            Self::App => &[],
            Self::Window => &[F::WindowId],
            Self::Database => &[F::DatabaseId],
            Self::Identity => &[F::AccountId],
            Self::Engine => &[F::ServerId, F::Projection],
            Self::Model => &[F::ServerId, F::Projection, F::Provider],
            Self::Http => &[F::AuthScope, F::Transport],
            Self::Plugin => &[F::WorkspaceId, F::PackageId, F::Digest],
            Self::Service => &[F::WorkspaceId, F::ServerId, F::AuthScope],
            Self::Connection => &[F::WorkspaceId, F::ConnectorId, F::AuthScope],
            Self::Container => &[F::WorkspaceId, F::Target, F::TaskScope],
            Self::Terminal => &[F::WorkspaceId, F::TerminalId],
            Self::Document => &[F::WorkspaceId, F::PreviewOrJobId],
            Self::Job => &[F::RunId],
            Self::Page => &[F::WindowId, F::PageId],
        }
    }
}

/// One identifier of a category's scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScopeField {
    WindowId,
    DatabaseId,
    AccountId,
    ServerId,
    Projection,
    Provider,
    AuthScope,
    Transport,
    WorkspaceId,
    PackageId,
    Digest,
    ConnectorId,
    Target,
    TaskScope,
    TerminalId,
    PreviewOrJobId,
    RunId,
    PageId,
}

/// One common part of a key. A part that does not concern the resource says so; a part that
/// concerns it but is not known yet has no value here at all, and the key is refused.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum KeyPart<T> {
    Known(T),
    /// The resource does not depend on this identity.
    NotApplicable,
}

impl<T> KeyPart<T> {
    pub const fn known(&self) -> Option<&T> {
        match self {
            Self::Known(value) => Some(value),
            Self::NotApplicable => None,
        }
    }
}

/// Which data root a resource belongs to, without keeping the path itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DataRootKey(Sha256Digest);

impl DataRootKey {
    /// The key of the data root at `path`.
    pub fn of_path(path: &std::path::Path) -> Self {
        Self(Sha256Digest::hash_bytes(path.as_os_str().as_encoded_bytes()))
    }
}

/// Opaque version of a credential. It counts replacements and never holds the credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CredentialEpoch(pub u64);

/// Why a key was refused. Nothing is looked up or started under it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum KeyError {
    #[error("a {kind:?} key does not name its {field:?}")]
    MissingScope { kind: ResourceKind, field: ScopeField },
    #[error("a {kind:?} key has no {field:?}")]
    UnexpectedScope { kind: ResourceKind, field: ScopeField },
    #[error("a {0:?} instance is not shared and must name its instance")]
    MissingInstance(ResourceKind),
    #[error("a {0:?} instance is shared and has no instance of its own")]
    UnexpectedInstance(ResourceKind),
    #[error("an endpoint that carries credentials or a query cannot be part of a key")]
    CredentialInEndpoint,
}

/// The parts every key has.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyBase {
    pub channel: BuildChannel,
    pub data_root: DataRootKey,
    pub account_epoch: KeyPart<AccountEpoch>,
    pub credential_epoch: KeyPart<CredentialEpoch>,
    /// Origin and base path; never user info or a query.
    pub endpoint: KeyPart<String>,
    /// Who started the resource and therefore stops it.
    pub manager: ServerOwner,
    pub purpose: KeyPart<EnginePurpose>,
    pub engine_generation: KeyPart<EngineGeneration>,
    pub config_revision: KeyPart<RevisionToken>,
}

impl KeyBase {
    /// A resource of this process that depends on no identity, endpoint or engine.
    pub const fn local(channel: BuildChannel, data_root: DataRootKey) -> KeyBase {
        KeyBase {
            channel,
            data_root,
            account_epoch: KeyPart::NotApplicable,
            credential_epoch: KeyPart::NotApplicable,
            endpoint: KeyPart::NotApplicable,
            manager: ServerOwner::Managed,
            purpose: KeyPart::NotApplicable,
            engine_generation: KeyPart::NotApplicable,
            config_revision: KeyPart::NotApplicable,
        }
    }
}

/// Identity of one resource (`runtime-resources.json` `key`, `whenBound`). Two requests share an
/// instance exactly when their keys are equal. Only [`ResourceKey::new`] builds one, so a key never
/// has an empty or missing identifier and never carries a credential.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ResourceKey {
    kind: ResourceKind,
    base: KeyBase,
    scope: BTreeMap<ScopeField, String>,
    workspace_id: Option<WorkspaceId>,
    session_id: Option<SessionId>,
    instance_id: Option<String>,
}

impl ResourceKey {
    pub fn new(kind: ResourceKind, base: KeyBase, scope: &[(ScopeField, &str)]) -> Result<ResourceKey, KeyError> {
        Self::build(kind, base, scope, None)
    }

    /// A key of a category whose instances are never shared.
    pub fn unshared(
        kind: ResourceKind,
        base: KeyBase,
        scope: &[(ScopeField, &str)],
        instance_id: &str,
    ) -> Result<ResourceKey, KeyError> {
        Self::build(kind, base, scope, Some(instance_id))
    }

    fn build(
        kind: ResourceKind,
        base: KeyBase,
        scope: &[(ScopeField, &str)],
        instance_id: Option<&str>,
    ) -> Result<ResourceKey, KeyError> {
        if base.endpoint.known().is_some_and(|endpoint| endpoint.contains(['@', '?', '#'])) {
            return Err(KeyError::CredentialInEndpoint);
        }
        let expected = kind.scope();
        let mut named = BTreeMap::new();
        for (field, value) in scope {
            if !expected.contains(field) {
                return Err(KeyError::UnexpectedScope { kind, field: *field });
            }
            if !value.trim().is_empty() {
                named.insert(*field, (*value).to_owned());
            }
        }
        if let Some(field) = expected.iter().find(|field| !named.contains_key(field)) {
            return Err(KeyError::MissingScope { kind, field: *field });
        }
        let instance_id = instance_id.map(str::trim).filter(|id| !id.is_empty()).map(str::to_owned);
        match (kind.is_shared(), &instance_id) {
            (true, Some(_)) => return Err(KeyError::UnexpectedInstance(kind)),
            (false, None) => return Err(KeyError::MissingInstance(kind)),
            _ => {}
        }
        Ok(ResourceKey { kind, base, scope: named, workspace_id: None, session_id: None, instance_id })
    }

    /// The same key bound to one workspace.
    #[must_use]
    pub fn in_workspace(mut self, workspace: WorkspaceId) -> ResourceKey {
        self.workspace_id = Some(workspace);
        self
    }

    /// The same key bound to one session.
    #[must_use]
    pub fn in_session(mut self, session: SessionId) -> ResourceKey {
        self.session_id = Some(session);
        self
    }

    pub const fn kind(&self) -> ResourceKind {
        self.kind
    }

    pub const fn base(&self) -> &KeyBase {
        &self.base
    }

    pub fn scope(&self, field: ScopeField) -> Option<&str> {
        self.scope.get(&field).map(String::as_str)
    }

    /// Whether this process started the resource and therefore stops it.
    pub fn is_managed(&self) -> bool {
        self.base.manager == ServerOwner::Managed
    }

    fn belongs_to_workspace(&self, workspace: &WorkspaceId) -> bool {
        self.workspace_id.as_ref() == Some(workspace) || self.scope(ScopeField::WorkspaceId) == Some(workspace.as_str())
    }
}

impl fmt::Debug for ResourceKey {
    /// Names the category and what the key depends on. Identifiers, endpoints and roots stay out.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResourceKey")
            .field("kind", &self.kind.name())
            .field("channel", &self.base.channel)
            .field("account_epoch", &self.base.account_epoch)
            .field("engine_generation", &self.base.engine_generation)
            .field("purpose", &self.base.purpose)
            .field("managed", &self.is_managed())
            .field("scope", &self.scope.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// Which identity changed. Everything started under the old one is fenced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FenceChange {
    /// The account epoch is now this one; everything keyed under an earlier epoch is old.
    Account(AccountEpoch),
    /// The credential was replaced; everything keyed under an earlier version is old.
    Credential(CredentialEpoch),
    /// The engine generation is now this one.
    EngineGeneration(EngineGeneration),
    /// The workspace closed or lost its trust. It may be opened again under the same key.
    Workspace(WorkspaceId),
}

// ── drivers ──────────────────────────────────────────────────────────────────────────────────

/// Set when nobody needs a start any more. A driver checks it between steps and gives up early.
#[derive(Clone, Debug, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub(crate) fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// What one start is for.
#[derive(Clone, Debug)]
pub struct StartContext {
    pub key: ResourceKey,
    pub generation: LeaseGeneration,
    pub cancel: CancelFlag,
}

/// Why a resource did not start.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the start failed: {}", code.as_str())]
pub struct StartFailure {
    /// A redacted label; never a message of the resource itself.
    pub code: DiagnosticLabel,
    /// Whether everything the start had created is confirmed gone.
    pub cleaned_up: bool,
}

impl StartFailure {
    /// A failed start that left nothing behind.
    pub fn clean(code: &str) -> StartFailure {
        StartFailure { code: DiagnosticLabel::sanitize(code), cleaned_up: true }
    }

    /// A failed start whose leftovers are not confirmed gone.
    pub fn with_leftovers(code: &str) -> StartFailure {
        StartFailure { code: DiagnosticLabel::sanitize(code), cleaned_up: false }
    }
}

/// How a stop ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReport {
    /// The instance and everything it started are gone.
    Released,
    /// The instance is gone, and another may take its place. Something it started is not known to be: the driver keeps
    /// that until it is, and says so whenever it is asked.
    Outlived,
    /// The driver cannot confirm that; the instance must be assumed to be alive.
    Unconfirmed,
}

/// Starts and stops the resources of one category. Every call happens outside the registry's lock
/// and off the caller's thread.
pub trait ResourceDriver<H>: Send + Sync {
    fn start_instance(&self, context: &StartContext) -> Result<H, StartFailure>;
    /// Stops an instance this process started, within `within_ms`.
    fn stop_instance(&self, handle: &H, within_ms: u32) -> StopReport;
    /// Closes this process's own connection to an instance someone else runs. It must not stop it.
    fn disconnect_instance(&self, handle: &H);
}

/// Work the registry hands to an executor.
pub type RuntimeWork = Box<dyn FnOnce() + Send>;

/// Runs starts and stops off the calling thread.
pub trait TaskExecutor: Send + Sync {
    fn execute(&self, label: &'static str, work: RuntimeWork) -> Result<(), TaskSubmitError>;
}

/// One thread per start or stop: each may block on a process or a socket, and one that hangs must
/// not hold back the others. The number is bounded by the number of slots.
#[derive(Clone, Copy, Debug, Default)]
pub struct ThreadExecutor;

impl TaskExecutor for ThreadExecutor {
    fn execute(&self, label: &'static str, work: RuntimeWork) -> Result<(), TaskSubmitError> {
        std::thread::Builder::new()
            .name(label.to_owned())
            .spawn(work)
            .map(drop)
            .map_err(|_| TaskSubmitError::WorkerStopped)
    }
}

// ── requests and results ─────────────────────────────────────────────────────────────────────

/// One request for a resource.
#[derive(Clone, Debug)]
pub struct AcquireRequest {
    pub key: ResourceKey,
    pub owner: LeaseOwner,
    /// Why the resource may start; its trigger id correlates the diagnostics.
    pub activation: ActivationRecord,
    /// How long the request waits before it fails with [`AcquireError::TimedOut`].
    pub wait_ms: u32,
}

/// Identity of one waiting request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WaiterId(u64);

/// Why a request did not get the resource.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AcquireError {
    #[error("the application is shutting down")]
    ShuttingDown,
    #[error("nothing can start a {0:?} resource")]
    NoDriver(ResourceKind),
    #[error("the {0:?} instance is in use and is not shared")]
    NotShareable(ResourceKind),
    #[error(transparent)]
    StartFailed(#[from] StartFailure),
    #[error("the resource was not ready in time")]
    TimedOut,
    #[error("the request was cancelled")]
    Cancelled,
    #[error("the identity the request was made under is no longer current")]
    Fenced,
    /// The request was answered, but its lease ended before it was used.
    #[error("the instance the request was given is no longer the ready one")]
    Invalidated,
    /// The request waited for the previous instance to stop and that ran out of time.
    #[error("the previous instance did not stop in time")]
    StopTimedOut,
    /// The previous instance is not confirmed gone, so no new one may start beside it.
    #[error("the previous instance is not confirmed stopped")]
    Quarantined,
}

impl AcquireError {
    /// The redacted error code diagnostics carry.
    pub fn code(&self) -> DiagnosticLabel {
        match self {
            Self::ShuttingDown => DiagnosticLabel::sanitize("shutting-down"),
            Self::NoDriver(_) => DiagnosticLabel::sanitize("no-driver"),
            Self::NotShareable(_) => DiagnosticLabel::sanitize("not-shareable"),
            Self::StartFailed(failure) => failure.code.clone(),
            Self::TimedOut => DiagnosticLabel::sanitize("acquire-timeout"),
            Self::Cancelled => DiagnosticLabel::sanitize("cancelled"),
            Self::Fenced => DiagnosticLabel::sanitize("stale-identity"),
            Self::Invalidated => DiagnosticLabel::sanitize("lease-invalidated"),
            Self::StopTimedOut => DiagnosticLabel::sanitize("stop-timeout"),
            Self::Quarantined => DiagnosticLabel::sanitize("stop-unconfirmed"),
        }
    }
}

/// A resource together with the lease that holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leased<H> {
    pub lease: ResourceLease,
    pub handle: H,
}

/// The immediate answer to a request.
#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub enum Acquisition<H> {
    /// The resource was ready; nothing was started.
    Ready(Leased<H>),
    /// The resource is starting, or an earlier instance is stopping.
    Waiting(WaiterId),
}

/// Where a waiting request stands. A decided one is answered once.
#[derive(Debug, PartialEq, Eq)]
pub enum WaiterPoll<H> {
    Pending,
    Ready(Leased<H>),
    Failed(AcquireError),
}

/// What the owner of a capability reports about it, apart from its runtime state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapabilityFacts {
    pub installation: InstallationState,
    pub activation: ActivationState,
    pub authorization: AuthorizationState,
    pub committed_digest: Option<codepuppy_contracts::entities::ContentDigest>,
    pub loaded_digest: Option<codepuppy_contracts::entities::ContentDigest>,
}

/// One slot as it stands, for tests, projections and diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotView {
    pub capability: OrthogonalCapabilityState,
    pub generation: LeaseGeneration,
    pub occupancy: Occupancy,
    pub waiters: usize,
    /// The instance's stop was not confirmed.
    pub quarantined: bool,
    pub idle_timer: bool,
}

impl SlotView {
    pub const fn state(&self) -> RuntimeState {
        self.capability.runtime
    }
}

/// What a shutdown achieved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShutdownReport {
    /// Instances of this process confirmed gone.
    pub stopped: usize,
    /// Instances of others this process only disconnected from.
    pub disconnected: usize,
    /// Requests that were still waiting and were told the application is closing.
    pub waiters_refused: usize,
    /// Instances, or starts, of this process not confirmed gone when the time ran out.
    pub owned_children_remaining: usize,
    /// Accepted background work that was begun and whose end was not known when the time ran out: settings
    /// and memory writes, prompts and every other job of the host. The registry knows of what
    /// [outlived](StopReport::Outlived) the instance that set it going.
    pub unconfirmed_work: usize,
    /// Accepted background work the time ran out for before it was begun. Nothing of it was done, and
    /// nothing of it will be.
    pub work_not_begun: usize,
}

// ── slots ────────────────────────────────────────────────────────────────────────────────────

struct Slot<H> {
    capability: OrthogonalCapabilityState,
    generation: LeaseGeneration,
    instance: Option<H>,
    /// The start of this generation has not returned yet.
    initializing: Option<CancelFlag>,
    /// A stop of this generation has not returned yet.
    stop_running: bool,
    stop_deadline: Option<MonotonicInstant>,
    quarantined: bool,
    waiting: BTreeSet<WaiterId>,
    /// Work without a waiter wants the instance ready.
    background_demand: bool,
    leases: BTreeMap<LeaseId, ResourceLease>,
    in_flight: usize,
    subscriptions: usize,
    recovery: usize,
}

impl<H> Slot<H> {
    fn new() -> Slot<H> {
        Slot {
            capability: OrthogonalCapabilityState {
                installation: InstallationState::Installed,
                activation: ActivationState::Enabled,
                authorization: AuthorizationState::NotRequired,
                runtime: RuntimeState::INITIAL,
                committed_digest: None,
                loaded_digest: None,
            },
            generation: LeaseGeneration::new(0),
            instance: None,
            initializing: None,
            stop_running: false,
            stop_deadline: None,
            quarantined: false,
            waiting: BTreeSet::new(),
            background_demand: false,
            leases: BTreeMap::new(),
            in_flight: 0,
            subscriptions: 0,
            recovery: 0,
        }
    }

    const fn state(&self) -> RuntimeState {
        self.capability.runtime
    }

    fn occupancy(&self) -> Occupancy {
        Occupancy {
            leases: self.leases.len(),
            in_flight: self.in_flight,
            subscriptions: self.subscriptions,
            recovery: self.recovery,
        }
    }

    /// Whether anything of this slot may still be alive.
    /// Whether `lease` still entitles its holder to the instance: it is the ready one and the lease
    /// was neither released nor revoked.
    fn honours(&self, lease: &ResourceLease) -> bool {
        self.is_ready_at(lease.generation) && self.leases.get(&lease.lease_id) == Some(lease)
    }

    fn is_ready_at(&self, generation: LeaseGeneration) -> bool {
        self.state() == RuntimeState::Ready && self.generation == generation
    }

    fn may_be_alive(&self) -> bool {
        self.instance.is_some() || self.initializing.is_some() || self.stop_running || self.quarantined
    }

    /// Steps the runtime dimension alone; a refused event leaves the slot as it was.
    fn step(&mut self, event: RuntimeEvent, diagnostics: &RuntimeDiagnostics) -> Result<(), TransitionError> {
        let from = self.capability.runtime;
        let (next, guard) = self.capability.step_runtime(event)?;
        self.capability = next;
        diagnostics.record_transition(from, event, next.runtime, guard);
        Ok(())
    }

    fn blocker_count(&mut self, blocker: IdleBlocker) -> Option<&mut usize> {
        match blocker {
            // Leases are counted by the leases themselves.
            IdleBlocker::Lease => None,
            IdleBlocker::InFlight => Some(&mut self.in_flight),
            IdleBlocker::Subscription => Some(&mut self.subscriptions),
            IdleBlocker::Recovery => Some(&mut self.recovery),
        }
    }
}

struct Waiter<H> {
    key: ResourceKey,
    owner: LeaseOwner,
    activation: ActivationRecord,
    asked_at: MonotonicInstant,
    wait_ms: u32,
    deadline: MonotonicInstant,
    decided: Option<Result<Leased<H>, AcquireError>>,
}

/// Work decided under the lock and done after it is released.
enum Effect<H> {
    Start(StartContext),
    Stop { key: ResourceKey, generation: LeaseGeneration, handle: H },
}

struct State<H> {
    slots: HashMap<ResourceKey, Slot<H>>,
    waiters: HashMap<WaiterId, Waiter<H>>,
    drivers: HashMap<ResourceKind, Arc<dyn ResourceDriver<H>>>,
    reaper: IdleReaper<ResourceKey>,
    policies: HashMap<ResourceKind, ReapPolicy>,
    next_generation: u64,
    next_waiter: u64,
    /// The identities in force. A key under an earlier one is refused for good.
    account_floor: Option<AccountEpoch>,
    credential_floor: Option<CredentialEpoch>,
    engine_floor: Option<EngineGeneration>,
    closing: bool,
    closed: ShutdownReport,
}

impl<H> State<H> {
    fn policy(&self, kind: ResourceKind) -> ReapPolicy {
        self.policies.get(&kind).copied().unwrap_or_else(|| ReapPolicy::for_kind(kind))
    }

    /// Whether `key` was made under an identity that is no longer in force.
    fn is_fenced(&self, key: &ResourceKey) -> bool {
        let base = key.base();
        is_older(base.account_epoch.known(), self.account_floor)
            || is_older(base.credential_epoch.known(), self.credential_floor)
            || is_older(base.engine_generation.known(), self.engine_floor)
    }
}

/// Whether a key part is older than the version in force. A part that does not apply never is.
fn is_older<T: PartialOrd>(own: Option<&T>, floor: Option<T>) -> bool {
    matches!((own, floor), (Some(own), Some(floor)) if *own < floor)
}

struct Inner<H> {
    state: Mutex<State<H>>,
    changed: Condvar,
    clock: Arc<dyn ClockPort>,
    ids: Arc<dyn IdMintPort>,
    executor: Arc<dyn TaskExecutor>,
    diagnostics: Arc<RuntimeDiagnostics>,
}

/// The registry. Cloning it clones a handle to the same slots.
pub struct ResourceRegistry<H: Clone + Send + 'static> {
    inner: Arc<Inner<H>>,
}

impl<H: Clone + Send + 'static> Clone for ResourceRegistry<H> {
    fn clone(&self) -> Self {
        Self { inner: Arc::clone(&self.inner) }
    }
}

impl<H: Clone + Send + 'static> fmt::Debug for ResourceRegistry<H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.lock();
        f.debug_struct("ResourceRegistry")
            .field("slots", &state.slots.len())
            .field("waiters", &state.waiters.len())
            .field("closing", &state.closing)
            .finish_non_exhaustive()
    }
}

/// How often a waiting thread looks at the clock again when nothing wakes it.
const RECHECK: Duration = Duration::from_millis(10);

impl<H: Clone + Send + 'static> ResourceRegistry<H> {
    pub fn new(
        clock: Arc<dyn ClockPort>,
        ids: Arc<dyn IdMintPort>,
        executor: Arc<dyn TaskExecutor>,
        diagnostics: Arc<RuntimeDiagnostics>,
    ) -> ResourceRegistry<H> {
        ResourceRegistry {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    slots: HashMap::new(),
                    waiters: HashMap::new(),
                    drivers: HashMap::new(),
                    reaper: IdleReaper::default(),
                    policies: HashMap::new(),
                    next_generation: 0,
                    next_waiter: 0,
                    account_floor: None,
                    credential_floor: None,
                    engine_floor: None,
                    closing: false,
                    closed: ShutdownReport::default(),
                }),
                changed: Condvar::new(),
                clock,
                ids,
                executor,
                diagnostics,
            }),
        }
    }

    /// Names the driver of one category. Registering starts nothing.
    pub fn register_driver(&self, kind: ResourceKind, driver: Arc<dyn ResourceDriver<H>>) {
        self.lock().drivers.insert(kind, driver);
    }

    /// Whether something can start resources of `kind`.
    pub fn has_driver(&self, kind: ResourceKind) -> bool {
        self.lock().drivers.contains_key(&kind)
    }

    /// Replaces the idle and stop limits of one category.
    pub fn set_policy(&self, kind: ResourceKind, policy: ReapPolicy) {
        self.lock().policies.insert(kind, policy);
    }

    pub fn diagnostics(&self) -> &Arc<RuntimeDiagnostics> {
        &self.inner.diagnostics
    }

    fn lock(&self) -> MutexGuard<'_, State<H>> {
        self.inner.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> MonotonicInstant {
        self.inner.clock.monotonic()
    }

    // ── acquire ──────────────────────────────────────────────────────────────────────────────

    /// Asks for the resource of `request.key`. Never blocks: a resource that is not ready is
    /// started, or waited for, on other threads, and the answer names the waiting request.
    pub fn acquire(&self, request: AcquireRequest) -> Result<Acquisition<H>, AcquireError> {
        self.tick();
        let mut effects = Vec::new();
        let answer = {
            let mut state = self.lock();
            self.admit(&mut state, request, &mut effects)
        };
        self.run(effects);
        answer
    }

    /// Starts the resource without anyone waiting for it (a prewarm). It changes nothing for a
    /// resource that is already starting, ready or stopping.
    pub fn prewarm(&self, key: ResourceKey, activation: &ActivationRecord) -> Result<(), AcquireError> {
        let mut effects = Vec::new();
        let answer = {
            let mut state = self.lock();
            match self.check_admission(&state, &key) {
                Err(error) => Err(error),
                Ok(()) => {
                    let slot = state.slots.entry(key.clone()).or_insert_with(Slot::new);
                    if slot.state() == RuntimeState::Dormant {
                        slot.background_demand = true;
                        self.begin_start(&mut state, &key, activation, &mut effects)
                    } else {
                        Ok(())
                    }
                }
            }
        };
        self.run(effects);
        answer
    }

    /// Asks for the resource and waits for it, within the request's own limit. Off the frame and
    /// input path only.
    pub fn acquire_blocking(&self, request: AcquireRequest) -> Result<Leased<H>, AcquireError> {
        match self.acquire(request)? {
            Acquisition::Ready(leased) => Ok(leased),
            Acquisition::Waiting(waiter) => self.wait(waiter),
        }
    }

    /// Waits until `waiter` is decided. Its own deadline bounds the wait.
    pub fn wait(&self, waiter: WaiterId) -> Result<Leased<H>, AcquireError> {
        loop {
            match self.poll(waiter) {
                WaiterPoll::Ready(leased) => return Ok(leased),
                WaiterPoll::Failed(error) => return Err(error),
                WaiterPoll::Pending => {
                    let state = self.lock();
                    if state.waiters.get(&waiter).is_some_and(|waiter| waiter.decided.is_none()) {
                        drop(self.inner.changed.wait_timeout(state, RECHECK).unwrap_or_else(PoisonError::into_inner));
                    }
                }
            }
        }
    }

    /// Where `waiter` stands. The decided answer is handed out once; after that, and for a waiter
    /// that was cancelled, the answer is [`AcquireError::Cancelled`]. A lease is only handed out
    /// while its instance is the ready one.
    pub fn poll(&self, waiter: WaiterId) -> WaiterPoll<H> {
        self.tick();
        let mut state = self.lock();
        match state.waiters.get(&waiter).map(|entry| entry.decided.is_some()) {
            None => WaiterPoll::Failed(AcquireError::Cancelled),
            Some(false) => WaiterPoll::Pending,
            Some(true) => match state.waiters.remove(&waiter).map(|entry| (entry.key, entry.decided)) {
                Some((key, Some(Ok(leased)))) => match state.slots.get_mut(&key) {
                    Some(slot) if slot.honours(&leased.lease) => WaiterPoll::Ready(leased),
                    slot => {
                        slot.and_then(|slot| slot.leases.remove(&leased.lease.lease_id));
                        WaiterPoll::Failed(AcquireError::Invalidated)
                    }
                },
                Some((_, Some(Err(error)))) => WaiterPoll::Failed(error),
                Some((_, None)) | None => WaiterPoll::Failed(AcquireError::Cancelled),
            },
        }
    }

    /// Withdraws one waiting request. Other waiters and lease holders are untouched. When it was
    /// the last demand for a start, the start is cancelled and its late result is disposed of.
    pub fn cancel_waiter(&self, waiter: WaiterId) -> bool {
        let mut effects = Vec::new();
        let known = {
            let mut state = self.lock();
            let Some(entry) = state.waiters.remove(&waiter) else { return false };
            match entry.decided {
                // The lease was minted but nobody picked it up.
                Some(Ok(leased)) => {
                    self.release_locked(&mut state, &entry.key, &leased.lease, &mut effects).ok();
                }
                Some(Err(_)) => {
                    let diagnostics = &self.inner.diagnostics;
                    if let Some(slot) = state.slots.get_mut(&entry.key) {
                        let remaining_demand = !slot.waiting.is_empty();
                        // Only a slot that still has something to settle records the withdrawal.
                        slot.step(RuntimeEvent::CancelWaiter { remaining_demand }, diagnostics).ok();
                    }
                }
                None => {
                    self.span(&entry, None, Some(&AcquireError::Cancelled));
                    self.withdraw(&mut state, &entry.key, waiter, &mut effects);
                }
            }
            true
        };
        self.run(effects);
        known
    }

    fn check_admission(&self, state: &State<H>, key: &ResourceKey) -> Result<(), AcquireError> {
        if state.closing {
            return Err(AcquireError::ShuttingDown);
        }
        if state.is_fenced(key) {
            return Err(AcquireError::Fenced);
        }
        if !state.drivers.contains_key(&key.kind()) {
            return Err(AcquireError::NoDriver(key.kind()));
        }
        Ok(())
    }

    fn admit(
        &self,
        state: &mut State<H>,
        request: AcquireRequest,
        effects: &mut Vec<Effect<H>>,
    ) -> Result<Acquisition<H>, AcquireError> {
        let AcquireRequest { key, owner, activation, wait_ms } = request;
        let now = self.now();
        let diagnostics = &self.inner.diagnostics;
        let refuse = |error: AcquireError| {
            diagnostics.record_span(CorrelationSpan::refused(key.kind(), &activation, &error));
            Err(error)
        };
        if let Err(error) = self.check_admission(state, &key) {
            return refuse(error);
        }
        let kind = key.kind();
        let slot = state.slots.entry(key.clone()).or_insert_with(Slot::new);
        if !kind.is_shared() && matches!(slot.state(), RuntimeState::Starting | RuntimeState::Ready) {
            return refuse(AcquireError::NotShareable(kind));
        }
        match slot.state() {
            RuntimeState::Ready => {
                if slot.step(RuntimeEvent::Acquire, diagnostics).is_err() {
                    return refuse(AcquireError::Quarantined);
                }
                let Some(handle) = slot.instance.clone() else { return refuse(AcquireError::Quarantined) };
                let lease = self.mint(slot, owner);
                let lease_count = slot.leases.len();
                state.reaper.cancel(&key);
                diagnostics.record_span(CorrelationSpan::acquired(kind, &activation, 0, true, lease_count));
                return Ok(Acquisition::Ready(Leased { lease, handle }));
            }
            RuntimeState::Starting => {
                slot.step(RuntimeEvent::Join, diagnostics).ok();
            }
            RuntimeState::Stopping => {
                slot.step(RuntimeEvent::Acquire, diagnostics).ok();
            }
            RuntimeState::Degraded => {
                slot.step(RuntimeEvent::Acquire, diagnostics).ok();
                if slot.stop_running || slot.initializing.is_some() {
                    return refuse(AcquireError::Quarantined);
                }
                if slot.instance.is_some() {
                    // The old instance is stopped first; the request waits for that.
                    self.drain_locked(state, &key, effects);
                } else if slot.quarantined {
                    // Leftovers nobody holds a handle to: only their owner can confirm they are gone.
                    return refuse(AcquireError::Quarantined);
                } else {
                    slot.step(RuntimeEvent::Reconciled { release_confirmed: true }, diagnostics).ok();
                    self.begin_start(state, &key, &activation, effects)?;
                }
            }
            RuntimeState::Dormant => self.begin_start(state, &key, &activation, effects)?,
        }
        let waiter = WaiterId(state.next_waiter);
        state.next_waiter = state.next_waiter.saturating_add(1);
        if let Some(slot) = state.slots.get_mut(&key) {
            slot.waiting.insert(waiter);
        }
        state.waiters.insert(
            waiter,
            Waiter {
                key,
                owner,
                activation,
                asked_at: now,
                wait_ms,
                deadline: after_millis(now, wait_ms),
                decided: None,
            },
        );
        Ok(Acquisition::Waiting(waiter))
    }

    /// Registers the one start of a dormant slot.
    fn begin_start(
        &self,
        state: &mut State<H>,
        key: &ResourceKey,
        activation: &ActivationRecord,
        effects: &mut Vec<Effect<H>>,
    ) -> Result<(), AcquireError> {
        let generation = LeaseGeneration::new(state.next_generation.saturating_add(1));
        let Some(slot) = state.slots.get_mut(key) else { return Err(AcquireError::Cancelled) };
        if slot.step(RuntimeEvent::Acquire, &self.inner.diagnostics).is_err() {
            return Err(AcquireError::Quarantined);
        }
        let cancel = CancelFlag::default();
        slot.generation = generation;
        slot.initializing = Some(cancel.clone());
        slot.quarantined = false;
        state.next_generation = generation.get();
        self.inner.diagnostics.record_activation(key.kind(), activation.clone());
        effects.push(Effect::Start(StartContext { key: key.clone(), generation, cancel }));
        Ok(())
    }

    fn mint(&self, slot: &mut Slot<H>, owner: LeaseOwner) -> ResourceLease {
        let lease = ResourceLease { lease_id: self.inner.ids.mint_lease_id(), owner, generation: slot.generation };
        slot.leases.insert(lease.lease_id, lease.clone());
        lease
    }

    /// Removes an undecided waiter from its slot; the last demand for a start cancels it.
    fn withdraw(&self, state: &mut State<H>, key: &ResourceKey, waiter: WaiterId, effects: &mut Vec<Effect<H>>) {
        let diagnostics = &self.inner.diagnostics;
        let Some(slot) = state.slots.get_mut(key) else { return };
        slot.waiting.remove(&waiter);
        let remaining_demand = !slot.waiting.is_empty() || slot.background_demand;
        if slot.state() == RuntimeState::Starting && !remaining_demand {
            if slot.step(RuntimeEvent::CancelLast, diagnostics).is_ok() {
                self.begin_stop(state, key, StopReason::NoDemand, effects);
            }
        } else {
            slot.step(RuntimeEvent::CancelWaiter { remaining_demand }, diagnostics).ok();
        }
    }

    // ── start and stop results ───────────────────────────────────────────────────────────────

    /// A start returned. Only the current generation of a slot that still wants it becomes ready;
    /// anything else is disposed of without touching a newer instance.
    fn finish_start(&self, context: &StartContext, result: Result<H, StartFailure>) {
        let StartContext { key, generation, .. } = context;
        let diagnostics = &self.inner.diagnostics;
        let mut effects = Vec::new();
        {
            let mut state = self.lock();
            let current = state.slots.get_mut(key).filter(|slot| slot.generation == *generation);
            match (current, result) {
                (None, Ok(handle)) => {
                    effects.push(Effect::Stop { key: key.clone(), generation: *generation, handle });
                }
                (None, Err(_)) => {}
                (Some(slot), result) => {
                    slot.initializing = None;
                    match (slot.state(), result) {
                        (RuntimeState::Starting, Ok(handle)) => {
                            let started = RuntimeEvent::Started { generation_matches_and_demand: true };
                            slot.step(started, diagnostics).ok();
                            slot.instance = Some(handle.clone());
                            slot.background_demand = false;
                            let waiting = std::mem::take(&mut slot.waiting);
                            self.hand_out(&mut state, key, waiting, &handle);
                            self.rearm(&mut state, key);
                        }
                        (RuntimeState::Starting, Err(failure)) => {
                            slot.step(RuntimeEvent::StartFailed, diagnostics).ok();
                            slot.quarantined = !failure.cleaned_up;
                            slot.background_demand = false;
                            let waiting = std::mem::take(&mut slot.waiting);
                            self.wake_all(&mut state, waiting, &AcquireError::StartFailed(failure));
                        }
                        (from, Ok(handle)) => {
                            // The start was cancelled, fenced or overdue. The instance is only
                            // disposed of; nobody gets it.
                            if from == RuntimeState::Stopping {
                                slot.step(RuntimeEvent::LateStarted, diagnostics).ok();
                            }
                            slot.instance = Some(handle.clone());
                            slot.stop_running = true;
                            effects.push(Effect::Stop { key: key.clone(), generation: *generation, handle });
                        }
                        (_, Err(failure)) => {
                            let report =
                                if failure.cleaned_up { StopReport::Released } else { StopReport::Unconfirmed };
                            self.settle_stop(&mut state, key, report, &mut effects);
                        }
                    }
                }
            }
        }
        self.inner.changed.notify_all();
        self.run(effects);
    }

    /// Gives every live waiter its own lease on the instance that just started.
    fn hand_out(&self, state: &mut State<H>, key: &ResourceKey, waiting: BTreeSet<WaiterId>, handle: &H) {
        let now = self.now();
        for id in waiting {
            let Some(owner) = state.waiters.get(&id).map(|waiter| waiter.owner.clone()) else { continue };
            let Some(slot) = state.slots.get_mut(key) else { return };
            let lease = self.mint(slot, owner);
            let lease_count = slot.leases.len();
            if let Some(waiter) = state.waiters.get_mut(&id) {
                let wait_ms = now.saturating_elapsed_since(waiter.asked_at) / 1_000_000;
                self.inner.diagnostics.record_span(CorrelationSpan::acquired(
                    key.kind(),
                    &waiter.activation,
                    wait_ms,
                    false,
                    lease_count,
                ));
                waiter.decided = Some(Ok(Leased { lease, handle: handle.clone() }));
            }
        }
    }

    fn wake_all(&self, state: &mut State<H>, waiting: BTreeSet<WaiterId>, error: &AcquireError) {
        for id in waiting {
            if let Some(waiter) = state.waiters.get_mut(&id) {
                self.span(waiter, None, Some(error));
                waiter.decided = Some(Err(error.clone()));
            }
        }
    }

    /// Takes back every lease on `key` that was granted and not picked up yet: the instance it is
    /// for is no longer handed out, so whoever asked is told `error`. A lease somebody holds stays
    /// theirs to release.
    fn revoke_unclaimed(&self, state: &mut State<H>, key: &ResourceKey, error: &AcquireError) {
        let Some(slot) = state.slots.get_mut(key) else { return };
        for waiter in state.waiters.values_mut().filter(|waiter| &waiter.key == key) {
            if let Some(Ok(leased)) = &waiter.decided {
                slot.leases.remove(&leased.lease.lease_id);
                self.span(waiter, None, Some(error));
                waiter.decided = Some(Err(error.clone()));
            }
        }
    }

    fn span(&self, waiter: &Waiter<H>, stop_reason: Option<StopReason>, error: Option<&AcquireError>) {
        let wait_ms = self.now().saturating_elapsed_since(waiter.asked_at) / 1_000_000;
        self.inner.diagnostics.record_span(CorrelationSpan {
            request_id: waiter.activation.trigger_id.clone(),
            kind: waiter.key.kind(),
            wait_ms: Some(wait_ms),
            cache_hit: Some(false),
            lease_count: 0,
            stop_reason,
            error_code: error.map(AcquireError::code),
        });
    }

    /// The slot just entered `Stopping`: cancels a running start or stops the instance.
    fn begin_stop(&self, state: &mut State<H>, key: &ResourceKey, reason: StopReason, effects: &mut Vec<Effect<H>>) {
        let policy = state.policy(key.kind());
        let deadline = after_millis(self.now(), policy.stop_within_ms);
        state.reaper.cancel(key);
        self.revoke_unclaimed(state, key, &AcquireError::Invalidated);
        let Some(slot) = state.slots.get_mut(key) else { return };
        slot.background_demand = false;
        slot.stop_deadline = Some(deadline);
        self.inner.diagnostics.record_stop(reason);
        if let Some(cancel) = &slot.initializing {
            cancel.cancel();
        }
        if let Some(handle) = slot.instance.clone()
            && !slot.stop_running
        {
            slot.stop_running = true;
            effects.push(Effect::Stop { key: key.clone(), generation: slot.generation, handle });
        }
    }

    fn finish_stop(&self, key: &ResourceKey, generation: LeaseGeneration, report: StopReport) {
        let mut effects = Vec::new();
        {
            let mut state = self.lock();
            if let Some(slot) = state.slots.get_mut(key).filter(|slot| slot.generation == generation) {
                slot.stop_running = false;
                self.settle_stop(&mut state, key, report, &mut effects);
            }
        }
        self.inner.changed.notify_all();
        self.run(effects);
    }

    /// Settles a slot whose old instance was reported gone, or not confirmed gone.
    fn settle_stop(&self, state: &mut State<H>, key: &ResourceKey, report: StopReport, effects: &mut Vec<Effect<H>>) {
        let kind = key.kind();
        let diagnostics = &self.inner.diagnostics;
        let (closing, fenced) = (state.closing, state.is_fenced(key));
        let Some(slot) = state.slots.get_mut(key) else { return };
        slot.stop_deadline = None;
        if report == StopReport::Unconfirmed {
            if slot.state() == RuntimeState::Stopping {
                slot.step(RuntimeEvent::StopFailed, diagnostics).ok();
            }
            slot.quarantined = true;
            let waiting = std::mem::take(&mut slot.waiting);
            self.wake_all(state, waiting, &AcquireError::Quarantined);
            return;
        }
        let gone = match slot.state() {
            RuntimeState::Stopping => RuntimeEvent::Stopped { release_confirmed: true },
            _ => RuntimeEvent::Reconciled { release_confirmed: true },
        };
        if slot.step(gone, diagnostics).is_err() {
            return;
        }
        let had_instance = slot.instance.take().is_some();
        slot.quarantined = false;
        slot.leases.clear();
        (slot.in_flight, slot.subscriptions, slot.recovery) = (0, 0, 0);
        if had_instance {
            if key.is_managed() {
                state.closed.stopped = state.closed.stopped.saturating_add(1);
                let is_left = usize::from(report == StopReport::Outlived);
                state.closed.unconfirmed_work = state.closed.unconfirmed_work.saturating_add(is_left);
            } else {
                state.closed.disconnected = state.closed.disconnected.saturating_add(1);
            }
        }
        // Whoever waited for the old instance to go gets a new generation, once.
        let next = state.slots.get(key).and_then(|slot| slot.waiting.first().copied());
        match next.and_then(|waiter| state.waiters.get(&waiter)).map(|waiter| waiter.activation.clone()) {
            Some(activation) if !closing && !fenced => {
                self.begin_start(state, key, &activation, effects).ok();
            }
            _ => {
                // A fenced or never shared key is never asked for again.
                if fenced || !kind.is_shared() {
                    state.slots.remove(key);
                }
            }
        }
    }

    // ── release and occupancy ────────────────────────────────────────────────────────────────

    /// Releases exactly `lease`. Another id, owner or generation, and a second release, change
    /// nothing and say so.
    pub fn release(&self, key: &ResourceKey, lease: &ResourceLease) -> Result<(), TransitionError> {
        let mut effects = Vec::new();
        let answer = {
            let mut state = self.lock();
            self.release_locked(&mut state, key, lease, &mut effects)
        };
        self.run(effects);
        answer
    }

    fn release_locked(
        &self,
        state: &mut State<H>,
        key: &ResourceKey,
        lease: &ResourceLease,
        effects: &mut Vec<Effect<H>>,
    ) -> Result<(), TransitionError> {
        let slot = state.slots.get_mut(key).ok_or(TransitionError::LeaseMismatch)?;
        let lease_matches = slot.leases.get(&lease.lease_id) == Some(lease);
        slot.step(RuntimeEvent::Release { lease_matches }, &self.inner.diagnostics)?;
        slot.leases.remove(&lease.lease_id);
        self.rearm(state, key);
        self.expire_due(state, effects);
        Ok(())
    }

    /// Releases every lease `owner` holds and withdraws every request it has waiting; others keep
    /// theirs. A window calls this when it closes.
    pub fn release_owned_by(&self, owner: &LeaseOwner) -> usize {
        let (held, waiting) = {
            let state = self.lock();
            let held: Vec<(ResourceKey, ResourceLease)> = state
                .slots
                .iter()
                .flat_map(|(key, slot)| slot.leases.values().map(move |lease| (key.clone(), lease.clone())))
                .filter(|(_, lease)| &lease.owner == owner)
                .collect();
            let waiting: Vec<WaiterId> =
                state.waiters.iter().filter(|(_, waiter)| &waiter.owner == owner).map(|(id, _)| *id).collect();
            (held, waiting)
        };
        for waiter in &waiting {
            self.cancel_waiter(*waiter);
        }
        held.iter().filter(|(key, lease)| self.release(key, lease).is_ok()).count()
    }

    /// Marks the ready instance of `generation` as held by `blocker` until the guard is dropped.
    /// `None` when that instance is not the ready one, or for [`IdleBlocker::Lease`], which only a
    /// lease expresses.
    pub fn occupy(
        &self,
        key: &ResourceKey,
        generation: LeaseGeneration,
        blocker: IdleBlocker,
    ) -> Option<OccupancyGuard<H>> {
        self.occupy_if(key, generation, blocker, |_| true)
    }

    /// Like [`Self::occupy`], for the holder of `lease`: `None` also when that lease ended. Both are
    /// decided at once, so nothing gets between the check and the use.
    pub fn occupy_under(
        &self,
        key: &ResourceKey,
        lease: &ResourceLease,
        blocker: IdleBlocker,
    ) -> Option<OccupancyGuard<H>> {
        self.occupy_if(key, lease.generation, blocker, |slot| slot.honours(lease))
    }

    fn occupy_if(
        &self,
        key: &ResourceKey,
        generation: LeaseGeneration,
        blocker: IdleBlocker,
        entitled: impl FnOnce(&Slot<H>) -> bool,
    ) -> Option<OccupancyGuard<H>> {
        let mut state = self.lock();
        let slot = state.slots.get_mut(key).filter(|slot| slot.is_ready_at(generation) && entitled(slot))?;
        let count = slot.blocker_count(blocker)?;
        *count = count.saturating_add(1);
        state.reaper.cancel(key);
        Some(OccupancyGuard { registry: self.clone(), key: key.clone(), generation, blocker })
    }

    /// Another lease on the ready instance of `generation`, for `owner`. `None` when that instance
    /// is not the ready one or is not shared; unlike [`Self::acquire`] this never starts one.
    pub fn join_ready(
        &self,
        key: &ResourceKey,
        generation: LeaseGeneration,
        owner: LeaseOwner,
        activation: &ActivationRecord,
    ) -> Option<Leased<H>> {
        let diagnostics = &self.inner.diagnostics;
        let mut state = self.lock();
        let shared = key.kind().is_shared();
        let slot = state.slots.get_mut(key).filter(|slot| shared && slot.is_ready_at(generation))?;
        let handle = slot.instance.clone()?;
        slot.step(RuntimeEvent::Acquire, diagnostics).ok()?;
        let lease = self.mint(slot, owner);
        diagnostics.record_span(CorrelationSpan::acquired(key.kind(), activation, 0, true, slot.leases.len()));
        state.reaper.cancel(key);
        Some(Leased { lease, handle })
    }

    fn vacate(&self, key: &ResourceKey, generation: LeaseGeneration, blocker: IdleBlocker) {
        let mut effects = Vec::new();
        {
            let mut state = self.lock();
            let Some(slot) = state.slots.get_mut(key).filter(|slot| slot.generation == generation) else { return };
            if let Some(count) = slot.blocker_count(blocker) {
                *count = count.saturating_sub(1);
            }
            self.rearm(&mut state, key);
            self.expire_due(&mut state, &mut effects);
        }
        self.run(effects);
    }

    /// Starts the idle timer of a ready instance nothing holds, and stops it otherwise.
    fn rearm(&self, state: &mut State<H>, key: &ResourceKey) {
        let policy = state.policy(key.kind());
        let Some(slot) = state.slots.get(key) else { return };
        if slot.state() == RuntimeState::Ready && slot.occupancy().is_idle() {
            if let Some(deadline) = policy.idle_deadline(self.now()) {
                state.reaper.arm(key, slot.generation, deadline);
            }
        } else {
            state.reaper.cancel(key);
        }
    }

    // ── time ─────────────────────────────────────────────────────────────────────────────────

    /// Acts on every limit that ran out: idle instances are reclaimed, overdue stops quarantined
    /// and overdue requests answered. It never waits, so the frame loop may call it.
    pub fn tick(&self) {
        let mut effects = Vec::new();
        let changed = {
            let mut state = self.lock();
            let overdue = self.time_out_stops(&mut state);
            self.drain_broken(&mut state, &mut effects);
            let answered = self.time_out_waiters(&mut state, &mut effects);
            self.expire_due(&mut state, &mut effects);
            overdue || answered || !effects.is_empty()
        };
        if changed {
            self.inner.changed.notify_all();
        }
        self.run(effects);
    }

    /// Stops every instance that broke. One whose stop was already refused waits for the next
    /// request instead, so a driver that cannot confirm is not asked in a loop.
    fn drain_broken(&self, state: &mut State<H>, effects: &mut Vec<Effect<H>>) {
        let broken: Vec<ResourceKey> = state
            .slots
            .iter()
            .filter(|(_, slot)| slot.state() == RuntimeState::Degraded)
            .filter(|(_, slot)| slot.instance.is_some() && !slot.stop_running && !slot.quarantined)
            .map(|(key, _)| key.clone())
            .collect();
        for key in &broken {
            self.drain_locked(state, key, effects);
        }
    }

    fn time_out_stops(&self, state: &mut State<H>) -> bool {
        let now = self.now();
        let overdue: Vec<ResourceKey> = state
            .slots
            .iter()
            .filter(|(_, slot)| slot.state() == RuntimeState::Stopping)
            .filter(|(_, slot)| slot.stop_deadline.is_some_and(|deadline| deadline <= now))
            .map(|(key, _)| key.clone())
            .collect();
        for key in &overdue {
            let Some(slot) = state.slots.get_mut(key) else { continue };
            slot.stop_deadline = None;
            if slot.step(RuntimeEvent::StopTimeout, &self.inner.diagnostics).is_ok() {
                slot.quarantined = true;
                let waiting = std::mem::take(&mut slot.waiting);
                self.wake_all(state, waiting, &AcquireError::StopTimedOut);
            }
        }
        !overdue.is_empty()
    }

    fn time_out_waiters(&self, state: &mut State<H>, effects: &mut Vec<Effect<H>>) -> bool {
        let now = self.now();
        let overdue: Vec<(WaiterId, ResourceKey)> = state
            .waiters
            .iter()
            .filter(|(_, waiter)| waiter.decided.is_none() && waiter.deadline <= now)
            .map(|(id, waiter)| (*id, waiter.key.clone()))
            .collect();
        for (id, key) in &overdue {
            self.wake_all(state, BTreeSet::from([*id]), &AcquireError::TimedOut);
            self.withdraw(state, key, *id, effects);
        }
        !overdue.is_empty()
    }

    fn expire_due(&self, state: &mut State<H>, effects: &mut Vec<Effect<H>>) {
        for expired in state.reaper.take_expired(self.now()) {
            self.expire_locked(state, &expired.key, expired.generation, effects).ok();
        }
    }

    /// Reclaims the instance of `generation` if it is still the ready one and nothing holds it.
    /// The check and the step happen under one lock, so a request that came first wins.
    pub fn expire_idle(&self, key: &ResourceKey, generation: LeaseGeneration) -> Result<(), TransitionError> {
        let mut effects = Vec::new();
        let answer = {
            let mut state = self.lock();
            self.expire_locked(&mut state, key, generation, &mut effects)
        };
        self.run(effects);
        answer
    }

    fn expire_locked(
        &self,
        state: &mut State<H>,
        key: &ResourceKey,
        generation: LeaseGeneration,
        effects: &mut Vec<Effect<H>>,
    ) -> Result<(), TransitionError> {
        let slot = state.slots.get_mut(key).ok_or(TransitionError::StaleGeneration)?;
        let still_idle = slot.generation == generation && slot.occupancy().is_idle();
        slot.step(RuntimeEvent::IdleExpired { still_idle }, &self.inner.diagnostics)?;
        self.begin_stop(state, key, StopReason::Idle, effects);
        Ok(())
    }

    // ── faults, fences and shutdown ──────────────────────────────────────────────────────────

    /// The instance of `generation` broke. Leases somebody holds stay releasable. The next [`Self::tick`] stops
    /// it, and a new one starts only when someone asks again.
    pub fn report_fault(&self, key: &ResourceKey, generation: LeaseGeneration) -> Result<(), TransitionError> {
        let mut state = self.lock();
        let slot = state
            .slots
            .get_mut(key)
            .filter(|slot| slot.generation == generation)
            .ok_or(TransitionError::StaleGeneration)?;
        slot.step(RuntimeEvent::Fault, &self.inner.diagnostics)?;
        state.reaper.cancel(key);
        self.revoke_unclaimed(&mut state, key, &AcquireError::Invalidated);
        self.inner.diagnostics.record_stop(StopReason::Fault);
        Ok(())
    }

    /// Stops the ready instance of `generation`, whoever holds it: what it was started with is no
    /// longer in force. Its key stays, so the next request gets a new instance once this one is gone.
    pub fn retire(&self, key: &ResourceKey, generation: LeaseGeneration) -> bool {
        self.fence_if(key, |slot| slot.is_ready_at(generation))
    }

    /// Has another instance take the place of the one of `key` that runs or starts, whoever holds it. Whoever waits goes on
    /// waiting, as long as they asked for from now on, and gets the next one: also who was given this one and did not
    /// pick it up yet. Whether it was handed out or gives way is decided here alone. Returns which one ran.
    pub fn replace(&self, key: &ResourceKey) -> Option<LeaseGeneration> {
        let mut effects = Vec::new();
        let ran = {
            let (now, mut state) = (self.now(), self.lock());
            let State { slots, waiters, .. } = &mut *state;
            let slot = slots.get_mut(key)?;
            for (id, waiter) in waiters.iter_mut().filter(|(_, waiter)| &waiter.key == key) {
                match waiter.decided.take() {
                    Some(Err(error)) => {
                        waiter.decided = Some(Err(error));
                        continue;
                    }
                    Some(Ok(leased)) => _ = slot.leases.remove(&leased.lease.lease_id),
                    None => {}
                }
                slot.waiting.insert(*id);
                waiter.deadline = after_millis(now, waiter.wait_ms);
            }
            let ran = (slot.state() == RuntimeState::Ready).then_some(slot.generation);
            if matches!(slot.state(), RuntimeState::Starting | RuntimeState::Ready)
                && slot.step(RuntimeEvent::Invalidate, &self.inner.diagnostics).is_ok()
            {
                self.begin_stop(&mut state, key, StopReason::Fenced, &mut effects);
            }
            ran
        };
        self.inner.changed.notify_all();
        self.run(effects);
        ran
    }

    /// [Stops](Self::retire) the instance of `generation` also while it is still starting: who waits for it is
    /// answered at once, and what comes up after that is stopped.
    pub fn end_generation(&self, key: &ResourceKey, generation: LeaseGeneration) -> bool {
        self.fence_if(key, |slot| {
            slot.is_ready_at(generation) || slot.generation == generation && slot.state() == RuntimeState::Starting
        })
    }

    fn fence_if(&self, key: &ResourceKey, is_meant: impl FnOnce(&Slot<H>) -> bool) -> bool {
        let mut effects = Vec::new();
        let is_meant = {
            let mut state = self.lock();
            let is_meant = state.slots.get(key).is_some_and(is_meant);
            if is_meant {
                self.fence_slot(&mut state, key, &AcquireError::Invalidated, StopReason::Fenced, &mut effects);
            }
            is_meant
        };
        self.inner.changed.notify_all();
        self.run(effects);
        is_meant
    }

    /// Stops a degraded instance again. It does nothing while a stop of it still runs.
    pub fn drain(&self, key: &ResourceKey) -> bool {
        let mut effects = Vec::new();
        let drained = {
            let mut state = self.lock();
            let ready = state.slots.get(key).is_some_and(|slot| {
                slot.state() == RuntimeState::Degraded && slot.instance.is_some() && !slot.stop_running
            });
            ready && self.drain_locked(&mut state, key, &mut effects)
        };
        self.run(effects);
        drained
    }

    fn drain_locked(&self, state: &mut State<H>, key: &ResourceKey, effects: &mut Vec<Effect<H>>) -> bool {
        let Some(slot) = state.slots.get_mut(key) else { return false };
        if slot.step(RuntimeEvent::Drain, &self.inner.diagnostics).is_err() {
            return false;
        }
        self.begin_stop(state, key, StopReason::Drained, effects);
        true
    }

    /// The owner checked the leftovers of a degraded instance the registry holds no handle to.
    pub fn confirm_released(&self, key: &ResourceKey, release_confirmed: bool) -> Result<(), TransitionError> {
        let mut state = self.lock();
        let slot = state.slots.get_mut(key).ok_or(TransitionError::UnconfirmedRelease)?;
        let release_confirmed = release_confirmed && slot.instance.is_none() && slot.initializing.is_none();
        slot.step(RuntimeEvent::Reconciled { release_confirmed }, &self.inner.diagnostics)?;
        slot.quarantined = false;
        Ok(())
    }

    /// Fences everything started under the identity that just changed: its waiters are told, also
    /// those whose lease was granted and not picked up yet, its instances stop, and a late result is
    /// disposed of. Resources of the new identity have their
    /// own keys and are not touched.
    pub fn invalidate(&self, change: &FenceChange) -> usize {
        let mut effects = Vec::new();
        let fenced = {
            let mut state = self.lock();
            match change {
                FenceChange::Account(epoch) => state.account_floor = state.account_floor.max(Some(*epoch)),
                FenceChange::Credential(epoch) => state.credential_floor = state.credential_floor.max(Some(*epoch)),
                FenceChange::EngineGeneration(generation) => {
                    state.engine_floor = state.engine_floor.max(Some(*generation));
                }
                FenceChange::Workspace(_) => {}
            }
            let old: Vec<ResourceKey> = state
                .slots
                .keys()
                .filter(|key| match change {
                    FenceChange::Workspace(workspace) => key.belongs_to_workspace(workspace),
                    _ => state.is_fenced(key),
                })
                .cloned()
                .collect();
            for key in &old {
                self.fence_slot(&mut state, key, &AcquireError::Fenced, StopReason::Fenced, &mut effects);
            }
            old.len()
        };
        self.inner.changed.notify_all();
        self.run(effects);
        fenced
    }

    fn fence_slot(
        &self,
        state: &mut State<H>,
        key: &ResourceKey,
        error: &AcquireError,
        reason: StopReason,
        effects: &mut Vec<Effect<H>>,
    ) {
        let diagnostics = &self.inner.diagnostics;
        // Before the slot stops, so that whoever asked is told why.
        self.revoke_unclaimed(state, key, error);
        let Some(slot) = state.slots.get_mut(key) else { return };
        let waiting = std::mem::take(&mut slot.waiting);
        match slot.state() {
            RuntimeState::Starting | RuntimeState::Ready => {
                if slot.step(RuntimeEvent::Invalidate, diagnostics).is_ok() {
                    self.begin_stop(state, key, reason, effects);
                }
            }
            RuntimeState::Degraded if slot.instance.is_some() && !slot.stop_running => {
                self.drain_locked(state, key, effects);
            }
            RuntimeState::Degraded if !slot.may_be_alive() => {
                slot.step(RuntimeEvent::Reconciled { release_confirmed: true }, diagnostics).ok();
            }
            RuntimeState::Dormant | RuntimeState::Degraded | RuntimeState::Stopping => {}
        }
        self.wake_all(state, waiting, error);
        let settled = state.slots.get(key).is_some_and(|slot| slot.state() == RuntimeState::Dormant);
        if settled && state.is_fenced(key) {
            state.slots.remove(key);
        }
    }

    /// Refuses new work, answers everyone still waiting, then stops what this process started and
    /// disconnects from the rest, within `within`. Off the frame path only. Running it again
    /// reports the same end.
    pub fn shutdown_and_drain(&self, within: Duration) -> ShutdownReport {
        let deadline = self.now().nanos().saturating_add(u64::try_from(within.as_nanos()).unwrap_or(u64::MAX));
        let mut effects = Vec::new();
        {
            let mut state = self.lock();
            if !state.closing {
                state.closing = true;
                state.closed = ShutdownReport::default();
            }
            let refused = state.waiters.values().filter(|waiter| !matches!(waiter.decided, Some(Err(_)))).count();
            state.closed.waiters_refused = state.closed.waiters_refused.saturating_add(refused);
            let keys: Vec<ResourceKey> = state.slots.keys().cloned().collect();
            for key in &keys {
                self.fence_slot(&mut state, key, &AcquireError::ShuttingDown, StopReason::Shutdown, &mut effects);
            }
        }
        self.inner.changed.notify_all();
        self.run(effects);
        loop {
            let state = self.lock();
            let alive = state.slots.iter().filter(|(_, slot)| slot.may_be_alive()).count();
            if alive == 0 || self.now().nanos() >= deadline {
                let owned_children_remaining =
                    state.slots.iter().filter(|(key, slot)| key.is_managed() && slot.may_be_alive()).count();
                return ShutdownReport { owned_children_remaining, ..state.closed };
            }
            drop(self.inner.changed.wait_timeout(state, RECHECK).unwrap_or_else(PoisonError::into_inner));
        }
    }

    // ── facts and views ──────────────────────────────────────────────────────────────────────

    /// Records what the owner of the capability reports about it. The runtime state is not part of
    /// it: only this registry's own steps change that.
    pub fn describe(&self, key: &ResourceKey, facts: CapabilityFacts) {
        let mut state = self.lock();
        let slot = state.slots.entry(key.clone()).or_insert_with(Slot::new);
        slot.capability = OrthogonalCapabilityState {
            installation: facts.installation,
            activation: facts.activation,
            authorization: facts.authorization,
            committed_digest: facts.committed_digest,
            loaded_digest: facts.loaded_digest,
            runtime: slot.capability.runtime,
        };
    }

    pub fn view(&self, key: &ResourceKey) -> Option<SlotView> {
        let state = self.lock();
        let slot = state.slots.get(key)?;
        Some(SlotView {
            capability: slot.capability,
            generation: slot.generation,
            occupancy: slot.occupancy(),
            waiters: slot.waiting.len(),
            quarantined: slot.quarantined,
            idle_timer: state.reaper.is_armed(key),
        })
    }

    /// The states of every known resource of `kind`. A resource nobody asked for has no slot and is
    /// dormant.
    pub fn states(&self, kind: ResourceKind) -> Vec<RuntimeState> {
        let state = self.lock();
        state.slots.iter().filter(|(key, _)| key.kind() == kind).map(|(_, slot)| slot.state()).collect()
    }

    /// Whether no resource of `kind` runs, starts or stops. One whose start failed and that left nothing behind
    /// is none of these.
    pub fn is_dormant(&self, kind: ResourceKind) -> bool {
        let state = self.lock();
        !state.slots.iter().any(|(key, slot)| key.kind() == kind && slot.may_be_alive())
    }

    /// Whether a resource of `kind` starts, ends or could not be ended: something of it may be there that nobody can hold.
    pub fn is_in_between(&self, kind: ResourceKind) -> bool {
        let is_so = |slot: &Slot<H>| slot.may_be_alive() && slot.state() != RuntimeState::Ready;
        self.lock().slots.iter().any(|(key, slot)| key.kind() == kind && is_so(slot))
    }

    // ── effects ──────────────────────────────────────────────────────────────────────────────

    fn run(&self, effects: Vec<Effect<H>>) {
        for effect in effects {
            match effect {
                Effect::Start(context) => self.run_start(context),
                Effect::Stop { key, generation, handle } => self.run_stop(key, generation, handle),
            }
        }
    }

    fn run_start(&self, context: StartContext) {
        let Some(driver) = self.lock().drivers.get(&context.key.kind()).cloned() else {
            self.finish_start(&context, Err(StartFailure::clean("no-driver")));
            return;
        };
        let registry = self.clone();
        let refused = context.clone();
        let work = move || {
            let mut pending = PendingStart { registry, context, returned: false };
            let result = driver.start_instance(&pending.context);
            pending.returned = true;
            pending.registry.finish_start(&pending.context, result);
        };
        if self.inner.executor.execute("runtime-start", Box::new(work)).is_err() {
            self.finish_start(&refused, Err(StartFailure::clean("worker-unavailable")));
        }
    }

    fn run_stop(&self, key: ResourceKey, generation: LeaseGeneration, handle: H) {
        let (driver, within_ms) = {
            let state = self.lock();
            (state.drivers.get(&key.kind()).cloned(), state.policy(key.kind()).stop_within_ms)
        };
        let Some(driver) = driver else {
            self.finish_stop(&key, generation, StopReport::Unconfirmed);
            return;
        };
        let registry = self.clone();
        let refused = key.clone();
        let work = move || {
            let mut pending = PendingStop { registry, key, generation, report: StopReport::Unconfirmed };
            pending.report = if pending.key.is_managed() {
                driver.stop_instance(&handle, within_ms)
            } else {
                driver.disconnect_instance(&handle);
                StopReport::Released
            };
        };
        if self.inner.executor.execute("runtime-stop", Box::new(work)).is_err() {
            self.finish_stop(&refused, generation, StopReport::Unconfirmed);
        }
    }
}

/// A start in progress. A driver that unwinds counts as a failed start with unknown leftovers, so
/// nobody waits for an answer that never comes.
struct PendingStart<H: Clone + Send + 'static> {
    registry: ResourceRegistry<H>,
    context: StartContext,
    returned: bool,
}

impl<H: Clone + Send + 'static> Drop for PendingStart<H> {
    fn drop(&mut self) {
        if !self.returned {
            self.registry.finish_start(&self.context, Err(StartFailure::with_leftovers("start-aborted")));
        }
    }
}

/// A stop in progress; it reports when it ends, however it ends.
struct PendingStop<H: Clone + Send + 'static> {
    registry: ResourceRegistry<H>,
    key: ResourceKey,
    generation: LeaseGeneration,
    report: StopReport,
}

impl<H: Clone + Send + 'static> Drop for PendingStop<H> {
    fn drop(&mut self) {
        self.registry.finish_stop(&self.key, self.generation, self.report);
    }
}

/// Holds an instance against idle reclamation while work, a subscription or a recovery needs it.
/// Dropping it lets go once.
pub struct OccupancyGuard<H: Clone + Send + 'static> {
    registry: ResourceRegistry<H>,
    key: ResourceKey,
    generation: LeaseGeneration,
    blocker: IdleBlocker,
}

impl<H: Clone + Send + 'static> Drop for OccupancyGuard<H> {
    fn drop(&mut self) {
        self.registry.vacate(&self.key, self.generation, self.blocker);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
