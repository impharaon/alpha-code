//! Runtime lifecycle contracts (ADR-059, design §4.9): startup phases, the five activation
//! policies and the reasons each admits, the six lifecycle scopes, the four orthogonal state
//! dimensions of a capability and the five-state runtime machine with its transition guards.
//!
//! Everything here is a pure value or a pure function. Who reports a state, who holds a lease
//! and who reconciles a degraded instance stay with the resource owners and the application
//! runtime; this module only fixes the vocabulary and the legal steps they share. The tables
//! mirror the versioned design inputs `runtime-components.json` and `runtime-transitions.json`
//! (alpha-work `docs/specs/codepuppy-native-upgrade/assets`).

use crate::entities::{ContentDigest, RequestId};

// ── scopes and phases ────────────────────────────────────────────────────────────────────────

/// The six scopes that decide what a running instance is visible to (ADR-059, ADR-060).
///
/// A scope is not a lease owner: only [`Application`](Self::Application),
/// [`Window`](Self::Window), [`Workspace`](Self::Workspace) and [`Session`](Self::Session)
/// hold leases ([`crate::primitives::LeaseOwner`]). Account and server scopes partition shared
/// keys but never own a lease; background work they need is held by the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LifecycleScope {
    Application,
    Account,
    Server,
    Window,
    Workspace,
    Session,
}

impl LifecycleScope {
    pub const ALL: [LifecycleScope; 6] = [
        LifecycleScope::Application,
        LifecycleScope::Account,
        LifecycleScope::Server,
        LifecycleScope::Window,
        LifecycleScope::Workspace,
        LifecycleScope::Session,
    ];

    /// Whether this scope is one of the four lease owners.
    pub const fn owns_leases(self) -> bool {
        matches!(self, Self::Application | Self::Window | Self::Workspace | Self::Session)
    }
}

/// Startup phases: trusted bootstrap, the native first frame, background recovery, on-demand
/// activation and actual execution (design §4.9, `runtime-components.json` `phases`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StartupPhase {
    L0,
    L1,
    L2,
    L3,
    L4,
}

impl StartupPhase {
    pub const ALL: [StartupPhase; 5] =
        [StartupPhase::L0, StartupPhase::L1, StartupPhase::L2, StartupPhase::L3, StartupPhase::L4];

    /// Whether work of this phase holds back the first frame. Only bootstrap and the first frame
    /// itself do; recovery, activation and execution interleave after it.
    pub const fn blocks_first_frame(self) -> bool {
        matches!(self, Self::L0 | Self::L1)
    }
}

// ── activation ───────────────────────────────────────────────────────────────────────────────

/// The concrete reason one activation happened. Every exception to "nothing starts until it is
/// needed" names one of these, never a generic background label (RX-01).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ActivationReason {
    ApplicationBootstrap,
    FirstFrameReady,
    /// Warming the current conversation; it may be preempted and may not cause external effects.
    Prewarm,
    Recovery,
    UserAction,
    ToolInvocation,
    ExplicitConnect,
    AuthorizationCheck,
    RequiredHook,
    CapabilityDiscovery,
    Subscription,
    Attachment,
    ScheduledTask,
    HealthCheck,
}

impl ActivationReason {
    pub const ALL: [ActivationReason; 14] = [
        ActivationReason::ApplicationBootstrap,
        ActivationReason::FirstFrameReady,
        ActivationReason::Prewarm,
        ActivationReason::Recovery,
        ActivationReason::UserAction,
        ActivationReason::ToolInvocation,
        ActivationReason::ExplicitConnect,
        ActivationReason::AuthorizationCheck,
        ActivationReason::RequiredHook,
        ActivationReason::CapabilityDiscovery,
        ActivationReason::Subscription,
        ActivationReason::Attachment,
        ActivationReason::ScheduledTask,
        ActivationReason::HealthCheck,
    ];

    /// Whether work started for this reason may sign in, dispatch a model request, execute a tool
    /// or incur billing. A prewarm never may (RT-02). This is necessary, not sufficient: the owner
    /// of each effect still checks its own admission.
    pub const fn permits_external_mutation_or_billing(self) -> bool {
        !matches!(self, Self::Prewarm)
    }
}

/// When a component may start, as its owner declares it. A component may declare several.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ActivationPolicy {
    OnStartup,
    AfterFirstFrame,
    OnDemand,
    OnEvent,
    OnSchedule,
}

impl ActivationPolicy {
    pub const ALL: [ActivationPolicy; 5] = [
        ActivationPolicy::OnStartup,
        ActivationPolicy::AfterFirstFrame,
        ActivationPolicy::OnDemand,
        ActivationPolicy::OnEvent,
        ActivationPolicy::OnSchedule,
    ];

    /// The reasons this policy admits (`runtime-components.json` `policies`).
    pub const fn reasons(self) -> &'static [ActivationReason] {
        use ActivationReason as R;
        match self {
            Self::OnStartup => &[R::ApplicationBootstrap],
            Self::AfterFirstFrame => &[R::FirstFrameReady, R::Prewarm, R::Recovery],
            Self::OnDemand => &[R::UserAction, R::ToolInvocation, R::ExplicitConnect, R::AuthorizationCheck],
            Self::OnEvent => &[
                R::RequiredHook,
                R::CapabilityDiscovery,
                R::Subscription,
                R::Attachment,
                R::Recovery,
                R::AuthorizationCheck,
            ],
            Self::OnSchedule => &[R::ScheduledTask, R::HealthCheck, R::Recovery],
        }
    }

    /// Whether a trigger with `reason` activates a component declared with this policy. A
    /// trigger no policy of the component admits activates nothing.
    pub fn admits(self, reason: ActivationReason) -> bool {
        self.reasons().contains(&reason)
    }
}

/// One activation as it is registered: what started, for which reason, in which scope and through
/// which trigger (RX-01, design §4.9). [`ActivationReason`] alone names only the kind of cause, so
/// two recoveries would look the same; the trigger and the subject are what trace each exception
/// back to one concrete service.
///
/// Only [`ActivationRecord::new`] builds one, so a record never lacks its subject and never names
/// a reason its policy does not admit.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ActivationRecord {
    /// The declared policy that let the component start.
    pub policy: ActivationPolicy,
    pub reason: ActivationReason,
    pub scope: LifecycleScope,
    /// The request, timer, event or recovery pass that asked for this activation.
    pub trigger_id: RequestId,
    /// The service, package or component that was activated, without surrounding whitespace.
    pub subject: String,
}

/// Why an activation cannot be registered; nothing may start under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum ActivationError {
    #[error("{policy:?} does not admit {reason:?}")]
    NotAdmitted { policy: ActivationPolicy, reason: ActivationReason },
    #[error("the activation names no service, package or component")]
    MissingSubject,
}

impl ActivationRecord {
    pub fn new(
        policy: ActivationPolicy,
        reason: ActivationReason,
        scope: LifecycleScope,
        trigger_id: RequestId,
        subject: &str,
    ) -> Result<Self, ActivationError> {
        if !policy.admits(reason) {
            return Err(ActivationError::NotAdmitted { policy, reason });
        }
        let subject = subject.trim();
        if subject.is_empty() {
            return Err(ActivationError::MissingSubject);
        }
        Ok(Self { policy, reason, scope, trigger_id, subject: subject.to_owned() })
    }
}

// ── the four orthogonal dimensions ───────────────────────────────────────────────────────────

/// Whether a capability is in the package ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallationState {
    NotInstalled,
    Installed,
}

/// The effective enable configuration of a capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActivationState {
    Enabled,
    Disabled,
}

/// The identity grant a capability needs, as its owner records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthorizationState {
    /// The capability needs no identity grant.
    NotRequired,
    /// A grant is needed and has not been given yet.
    Required,
    Authorized,
    /// A grant was given and withdrawn; using the capability checks again.
    Revoked,
}

impl AuthorizationState {
    /// Whether using the capability must first check its grant with the owner. A grant that is
    /// still valid is reused as it is (RX-03).
    pub const fn needs_check(self) -> bool {
        matches!(self, Self::Required | Self::Revoked)
    }
}

/// The lifecycle of one running instance as its resource owner reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuntimeState {
    Dormant,
    Starting,
    Ready,
    Degraded,
    Stopping,
}

impl RuntimeState {
    pub const ALL: [RuntimeState; 5] = [
        RuntimeState::Dormant,
        RuntimeState::Starting,
        RuntimeState::Ready,
        RuntimeState::Degraded,
        RuntimeState::Stopping,
    ];
    pub const INITIAL: RuntimeState = RuntimeState::Dormant;

    /// The state's name in `runtime-transitions.json`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Dormant => "Dormant",
            Self::Starting => "Starting",
            Self::Ready => "Ready",
            Self::Degraded => "Degraded",
            Self::Stopping => "Stopping",
        }
    }
}

/// The four dimensions of one capability side by side, with the content digests that decide
/// `PendingReload`. They are independent: installing, enabling and authorizing a connector does
/// not start it, and reclaiming an idle instance changes its runtime state alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OrthogonalCapabilityState {
    pub installation: InstallationState,
    pub activation: ActivationState,
    pub authorization: AuthorizationState,
    pub runtime: RuntimeState,
    /// Content the package ledger committed.
    pub committed_digest: Option<ContentDigest>,
    /// Content the current engine generation accepted; process liveness never decides it.
    pub loaded_digest: Option<ContentDigest>,
}

impl OrthogonalCapabilityState {
    /// Steps the runtime dimension alone. Every other dimension, the committed digest and the
    /// loaded digest are carried over unchanged, so idle reclamation back to `Dormant` keeps the
    /// grant and what the engine loaded. An illegal step leaves the whole state as it was.
    pub fn step_runtime(&self, event: RuntimeEvent) -> Result<(Self, TransitionGuard), TransitionError> {
        let (runtime, guard) = step_runtime_state(self.runtime, event)?;
        Ok((Self { runtime, ..*self }, guard))
    }

    /// Whether committed content waits for the engine to load it: only when the committed digest
    /// differs from the loaded one. Starting, stopping or idling never makes a reload pending.
    pub fn pending_reload(&self) -> bool {
        self.committed_digest.is_some() && self.committed_digest != self.loaded_digest
    }
}

// ── the runtime state machine ────────────────────────────────────────────────────────────────

/// Something that happened to an instance, with the guard facts its owner checked atomically.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuntimeEvent {
    /// A caller asks for the instance.
    Acquire,
    /// Another caller joins a start already under way for the same shareable key.
    Join,
    /// One waiter withdraws; `remaining_demand` says whether anyone else still waits.
    CancelWaiter {
        remaining_demand: bool,
    },
    /// The start finished; true when it belongs to the current generation and is still wanted.
    Started {
        generation_matches_and_demand: bool,
    },
    StartFailed,
    /// The last waiter withdrew before the start finished.
    CancelLast,
    /// The identity, credentials or engine generation the instance was started under changed.
    Invalidate,
    /// A lease is released; `lease_matches` says whether its id, owner and generation match.
    Release {
        lease_matches: bool,
    },
    /// The idle timer fired; `still_idle` is the atomic recheck of leases, work and generation.
    IdleExpired {
        still_idle: bool,
    },
    Fault,
    /// The owner drains a degraded instance.
    Drain,
    /// The owner reconciled a degraded instance; `release_confirmed` says it is really gone.
    Reconciled {
        release_confirmed: bool,
    },
    /// A start of the old generation finished after the stop began.
    LateStarted,
    StopFailed,
    StopTimeout,
    /// The stop finished; `release_confirmed` says the instance is really gone.
    Stopped {
        release_confirmed: bool,
    },
}

impl RuntimeEvent {
    /// The event's name in `runtime-transitions.json`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Acquire => "Acquire",
            Self::Join => "Join",
            Self::CancelWaiter { .. } => "CancelWaiter",
            Self::Started { .. } => "Started",
            Self::StartFailed => "StartFailed",
            Self::CancelLast => "CancelLast",
            Self::Invalidate => "Invalidate",
            Self::Release { .. } => "Release",
            Self::IdleExpired { .. } => "IdleExpired",
            Self::Fault => "Fault",
            Self::Drain => "Drain",
            Self::Reconciled { .. } => "Reconciled",
            Self::LateStarted => "LateStarted",
            Self::StopFailed => "StopFailed",
            Self::StopTimeout => "StopTimeout",
            Self::Stopped { .. } => "Stopped",
        }
    }
}

/// The condition a legal transition carries: what the owner must do or must have checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransitionGuard {
    AdmittedAndUnoccupied,
    SameShareableKey,
    OtherDemand,
    CurrentGenerationAndDemand,
    NotifyAllAndCleanPartial,
    NoDemand,
    FenceOldGeneration,
    RevalidateAndCancelIdle,
    MatchingLease,
    AtomicIdleRecheck,
    IsolateAndNotify,
    RemoveOnlyMatchingWaiter,
    ReconcileOrReportUnavailable,
    OwnedCleanupOnly,
    ReleaseConfirmed,
    BoundedWait,
    DisposeOldOnly,
    QuarantineAndNotifyAll,
}

impl TransitionGuard {
    /// The guard's name in `runtime-transitions.json`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::AdmittedAndUnoccupied => "AdmittedAndUnoccupied",
            Self::SameShareableKey => "SameShareableKey",
            Self::OtherDemand => "OtherDemand",
            Self::CurrentGenerationAndDemand => "CurrentGenerationAndDemand",
            Self::NotifyAllAndCleanPartial => "NotifyAllAndCleanPartial",
            Self::NoDemand => "NoDemand",
            Self::FenceOldGeneration => "FenceOldGeneration",
            Self::RevalidateAndCancelIdle => "RevalidateAndCancelIdle",
            Self::MatchingLease => "MatchingLease",
            Self::AtomicIdleRecheck => "AtomicIdleRecheck",
            Self::IsolateAndNotify => "IsolateAndNotify",
            Self::RemoveOnlyMatchingWaiter => "RemoveOnlyMatchingWaiter",
            Self::ReconcileOrReportUnavailable => "ReconcileOrReportUnavailable",
            Self::OwnedCleanupOnly => "OwnedCleanupOnly",
            Self::ReleaseConfirmed => "ReleaseConfirmed",
            Self::BoundedWait => "BoundedWait",
            Self::DisposeOldOnly => "DisposeOldOnly",
            Self::QuarantineAndNotifyAll => "QuarantineAndNotifyAll",
        }
    }
}

/// Why an event was rejected. A rejected event changes nothing (`RejectWithoutMutation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum TransitionError {
    /// The transition table lists no step for this event in this state, or the event's own
    /// guard fact rules the step out (the last waiter withdraws as `CancelLast`).
    #[error("{} is not a legal event in {}", event.name(), from.name())]
    IllegalTransition { from: RuntimeState, event: RuntimeEvent },
    /// A result or timer of an older generation, or an idle expiry the recheck overtook; it is
    /// discarded and only the old work is disposed of.
    #[error("the event belongs to a stale generation")]
    StaleGeneration,
    /// The instance is not confirmed gone, so it cannot return to `Dormant` or be rebuilt.
    #[error("the release of the instance is not confirmed")]
    UnconfirmedRelease,
    /// The released lease does not match one the instance issued.
    #[error("the released lease does not match")]
    LeaseMismatch,
}

/// The state after a legal step and the guard that step carries.
pub type TransitionOutcome = (RuntimeState, TransitionGuard);

/// Applies `event` to an instance in `state` (`runtime-transitions.json`).
///
/// The function is pure: the caller keeps `state` when an error comes back. The listed pairs are
/// checked first, so an unlisted pair is `IllegalTransition` whatever its guard facts say; then
/// the event's own guard fact decides between the listed step and its typed rejection.
pub fn step_runtime_state(state: RuntimeState, event: RuntimeEvent) -> Result<TransitionOutcome, TransitionError> {
    use RuntimeEvent as E;
    use RuntimeState as S;
    use TransitionGuard as G;

    let illegal = TransitionError::IllegalTransition { from: state, event };
    let confirmed = |confirmed: bool, to: RuntimeState| {
        if confirmed { Ok((to, G::ReleaseConfirmed)) } else { Err(TransitionError::UnconfirmedRelease) }
    };
    let lease = |matches: bool| {
        if matches { Ok((state, G::MatchingLease)) } else { Err(TransitionError::LeaseMismatch) }
    };
    match (state, event) {
        (S::Dormant, E::Acquire) => Ok((S::Starting, G::AdmittedAndUnoccupied)),

        (S::Starting, E::Join) => Ok((S::Starting, G::SameShareableKey)),
        (S::Starting, E::CancelWaiter { remaining_demand: true }) => Ok((S::Starting, G::OtherDemand)),
        (S::Starting, E::CancelWaiter { remaining_demand: false }) => Err(illegal),
        (S::Starting, E::Started { generation_matches_and_demand: true }) => {
            Ok((S::Ready, G::CurrentGenerationAndDemand))
        }
        (S::Starting, E::Started { generation_matches_and_demand: false }) => Err(TransitionError::StaleGeneration),
        (S::Starting, E::StartFailed) => Ok((S::Degraded, G::NotifyAllAndCleanPartial)),
        (S::Starting, E::CancelLast) => Ok((S::Stopping, G::NoDemand)),
        (S::Starting, E::Invalidate) => Ok((S::Stopping, G::FenceOldGeneration)),

        (S::Ready, E::Acquire) => Ok((S::Ready, G::RevalidateAndCancelIdle)),
        (S::Ready, E::Release { lease_matches }) => lease(lease_matches),
        (S::Ready, E::IdleExpired { still_idle: true }) => Ok((S::Stopping, G::AtomicIdleRecheck)),
        (S::Ready, E::IdleExpired { still_idle: false }) => Err(TransitionError::StaleGeneration),
        (S::Ready, E::Invalidate) => Ok((S::Stopping, G::FenceOldGeneration)),
        (S::Ready, E::Fault) => Ok((S::Degraded, G::IsolateAndNotify)),

        (S::Degraded, E::CancelWaiter { .. }) => Ok((S::Degraded, G::RemoveOnlyMatchingWaiter)),
        (S::Degraded, E::Release { lease_matches }) => lease(lease_matches),
        (S::Degraded, E::Acquire) => Ok((S::Degraded, G::ReconcileOrReportUnavailable)),
        (S::Degraded, E::Drain) => Ok((S::Stopping, G::OwnedCleanupOnly)),
        (S::Degraded, E::Reconciled { release_confirmed }) => confirmed(release_confirmed, S::Dormant),

        (S::Stopping, E::CancelWaiter { .. }) => Ok((S::Stopping, G::RemoveOnlyMatchingWaiter)),
        (S::Stopping, E::Release { lease_matches }) => lease(lease_matches),
        (S::Stopping, E::Acquire) => Ok((S::Stopping, G::BoundedWait)),
        (S::Stopping, E::LateStarted) => Ok((S::Stopping, G::DisposeOldOnly)),
        (S::Stopping, E::StopFailed | E::StopTimeout) => Ok((S::Degraded, G::QuarantineAndNotifyAll)),
        (S::Stopping, E::Stopped { release_confirmed }) => confirmed(release_confirmed, S::Dormant),

        _ => Err(illegal),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
