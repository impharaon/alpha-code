//! RT-02, RT-03, RX-01, RX-03: the runtime vocabulary replayed against the design inputs.
//!
//! `TRANSITIONS` and `COMPONENTS` are verbatim excerpts of `runtime-transitions.json` and the
//! `blocking` / `policies` members of `runtime-components.json` at alpha-work
//! `4ada2930d732bfe1b1b75350e8edda9b5c5d3f99` (`docs/specs/codepuppy-native-upgrade/assets`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::Deserialize;

use super::*;
use crate::primitives::LeaseOwner;

const TRANSITIONS: &str = r#"{
  "initial": "Dormant",
  "states": ["Dormant","Starting","Ready","Degraded","Stopping"],
  "transitions": [
    {"from":"Dormant","event":"Acquire","to":"Starting","guard":"AdmittedAndUnoccupied"},
    {"from":"Starting","event":"Join","to":"Starting","guard":"SameShareableKey"},
    {"from":"Starting","event":"CancelWaiter","to":"Starting","guard":"OtherDemand"},
    {"from":"Starting","event":"Started","to":"Ready","guard":"CurrentGenerationAndDemand"},
    {"from":"Starting","event":"StartFailed","to":"Degraded","guard":"NotifyAllAndCleanPartial"},
    {"from":"Starting","event":"CancelLast","to":"Stopping","guard":"NoDemand"},
    {"from":"Starting","event":"Invalidate","to":"Stopping","guard":"FenceOldGeneration"},
    {"from":"Ready","event":"Acquire","to":"Ready","guard":"RevalidateAndCancelIdle"},
    {"from":"Ready","event":"Release","to":"Ready","guard":"MatchingLease"},
    {"from":"Ready","event":"IdleExpired","to":"Stopping","guard":"AtomicIdleRecheck"},
    {"from":"Ready","event":"Invalidate","to":"Stopping","guard":"FenceOldGeneration"},
    {"from":"Ready","event":"Fault","to":"Degraded","guard":"IsolateAndNotify"},
    {"from":"Degraded","event":"CancelWaiter","to":"Degraded","guard":"RemoveOnlyMatchingWaiter"},
    {"from":"Degraded","event":"Release","to":"Degraded","guard":"MatchingLease"},
    {"from":"Degraded","event":"Acquire","to":"Degraded","guard":"ReconcileOrReportUnavailable"},
    {"from":"Degraded","event":"Drain","to":"Stopping","guard":"OwnedCleanupOnly"},
    {"from":"Degraded","event":"Reconciled","to":"Dormant","guard":"ReleaseConfirmed"},
    {"from":"Stopping","event":"CancelWaiter","to":"Stopping","guard":"RemoveOnlyMatchingWaiter"},
    {"from":"Stopping","event":"Release","to":"Stopping","guard":"MatchingLease"},
    {"from":"Stopping","event":"Acquire","to":"Stopping","guard":"BoundedWait"},
    {"from":"Stopping","event":"LateStarted","to":"Stopping","guard":"DisposeOldOnly"},
    {"from":"Stopping","event":"StopFailed","to":"Degraded","guard":"QuarantineAndNotifyAll"},
    {"from":"Stopping","event":"StopTimeout","to":"Degraded","guard":"QuarantineAndNotifyAll"},
    {"from":"Stopping","event":"Stopped","to":"Dormant","guard":"ReleaseConfirmed"}
  ]
}"#;

const COMPONENTS: &str = r#"{
  "blocking": ["L0","L1"],
  "policies": {
    "OnStartup": ["ApplicationBootstrap"],
    "AfterFirstFrame": ["FirstFrameReady","Prewarm","Recovery"],
    "OnDemand": ["UserAction","ToolInvocation","ExplicitConnect","AuthorizationCheck"],
    "OnEvent": ["RequiredHook","CapabilityDiscovery","Subscription","Attachment","Recovery","AuthorizationCheck"],
    "OnSchedule": ["ScheduledTask","HealthCheck","Recovery"]
  }
}"#;

#[derive(Deserialize)]
struct TransitionTable {
    initial: String,
    states: Vec<String>,
    transitions: Vec<Edge>,
}

#[derive(Deserialize)]
struct Edge {
    from: String,
    event: String,
    to: String,
    guard: String,
}

#[derive(Deserialize)]
struct Components {
    blocking: Vec<String>,
    policies: BTreeMap<String, Vec<String>>,
}

fn table() -> TransitionTable {
    serde_json::from_str(TRANSITIONS).unwrap()
}

/// Every event with each value of its guard fact.
fn every_event() -> Vec<RuntimeEvent> {
    use RuntimeEvent as E;
    let mut events = vec![
        E::Acquire,
        E::Join,
        E::StartFailed,
        E::CancelLast,
        E::Invalidate,
        E::Fault,
        E::Drain,
        E::LateStarted,
        E::StopFailed,
        E::StopTimeout,
    ];
    for fact in [true, false] {
        events.extend([
            E::CancelWaiter { remaining_demand: fact },
            E::Started { generation_matches_and_demand: fact },
            E::Release { lease_matches: fact },
            E::IdleExpired { still_idle: fact },
            E::Reconciled { release_confirmed: fact },
            E::Stopped { release_confirmed: fact },
        ]);
    }
    events
}

/// The event named `name` with the guard fact that lets its listed step happen.
fn passing(name: &str) -> RuntimeEvent {
    use RuntimeEvent as E;
    let passes = |event: &RuntimeEvent| match event {
        E::CancelWaiter { remaining_demand: fact }
        | E::Started { generation_matches_and_demand: fact }
        | E::Release { lease_matches: fact }
        | E::IdleExpired { still_idle: fact }
        | E::Reconciled { release_confirmed: fact }
        | E::Stopped { release_confirmed: fact } => *fact,
        _ => true,
    };
    every_event().into_iter().find(|event| event.name() == name && passes(event)).unwrap()
}

fn state(name: &str) -> RuntimeState {
    RuntimeState::ALL.into_iter().find(|state| state.name() == name).unwrap()
}

fn reason(name: &str) -> ActivationReason {
    ActivationReason::ALL.into_iter().find(|reason| format!("{reason:?}") == name).unwrap()
}

#[test]
fn the_machine_has_the_designed_states_and_starts_dormant() {
    let table = table();
    assert_eq!(RuntimeState::INITIAL.name(), table.initial);
    assert_eq!(RuntimeState::ALL.map(RuntimeState::name).to_vec(), table.states);
}

#[test]
fn all_24_designed_transitions_take_their_step_with_their_guard() {
    let table = table();
    assert_eq!(table.transitions.len(), 24);
    for edge in &table.transitions {
        let (to, guard) = step_runtime_state(state(&edge.from), passing(&edge.event))
            .unwrap_or_else(|error| panic!("{} --{}--> rejected: {error}", edge.from, edge.event));
        assert_eq!(
            (to.name(), guard.name()),
            (edge.to.as_str(), edge.guard.as_str()),
            "{} --{}",
            edge.from,
            edge.event
        );
    }
}

#[test]
fn every_unlisted_state_event_pair_is_rejected_whatever_its_guard_fact() {
    let listed: BTreeSet<(String, String)> =
        table().transitions.into_iter().map(|edge| (edge.from, edge.event)).collect();
    assert_eq!(listed.len(), 24, "one step per listed pair");
    let mut unlisted = 0;
    for from in RuntimeState::ALL {
        for event in every_event() {
            if listed.contains(&(from.name().to_owned(), event.name().to_owned())) {
                continue;
            }
            unlisted += 1;
            assert_eq!(
                step_runtime_state(from, event),
                Err(TransitionError::IllegalTransition { from, event }),
                "{from:?} {event:?}"
            );
        }
    }
    // 5 states x 16 events less the 24 listed pairs; the 20 unlisted pairs of the six guarded
    // events are tried with both guard facts.
    assert_eq!(unlisted, (5 * 16 - 24) + 20, "every unlisted pair was tried");
}

#[test]
fn a_failed_guard_fact_is_a_typed_rejection_not_a_step() {
    use RuntimeEvent as E;
    use RuntimeState as S;
    let step = step_runtime_state;
    assert_eq!(
        step(S::Starting, E::Started { generation_matches_and_demand: false }),
        Err(TransitionError::StaleGeneration)
    );
    assert_eq!(step(S::Ready, E::IdleExpired { still_idle: false }), Err(TransitionError::StaleGeneration));
    for held in [S::Ready, S::Degraded, S::Stopping] {
        assert_eq!(step(held, E::Release { lease_matches: false }), Err(TransitionError::LeaseMismatch), "{held:?}");
        assert_eq!(step(held, E::Release { lease_matches: true }), Ok((held, TransitionGuard::MatchingLease)));
    }
    assert_eq!(step(S::Stopping, E::Stopped { release_confirmed: false }), Err(TransitionError::UnconfirmedRelease));
    assert_eq!(step(S::Degraded, E::Reconciled { release_confirmed: false }), Err(TransitionError::UnconfirmedRelease));
    // The last waiter of a start withdraws as `CancelLast`; a waiter of a degraded or stopping
    // instance withdraws on its own without interrupting the others or the cleanup.
    let last = E::CancelWaiter { remaining_demand: false };
    assert_eq!(step(S::Starting, last), Err(TransitionError::IllegalTransition { from: S::Starting, event: last }));
    assert_eq!(step(S::Degraded, last), Ok((S::Degraded, TransitionGuard::RemoveOnlyMatchingWaiter)));
    assert_eq!(step(S::Stopping, last), Ok((S::Stopping, TransitionGuard::RemoveOnlyMatchingWaiter)));
}

/// Replays `events` from `start`, returning every state reached.
fn walk(start: RuntimeState, events: &[RuntimeEvent]) -> Vec<RuntimeState> {
    let mut state = start;
    let mut seen = vec![state];
    for event in events {
        state = step_runtime_state(state, *event).unwrap_or_else(|error| panic!("{state:?} {event:?}: {error}")).0;
        seen.push(state);
    }
    seen
}

#[test]
fn first_use_fault_drain_and_reacquire_follow_the_lifecycle() {
    use RuntimeEvent as E;
    use RuntimeState as S;
    let seen = walk(
        S::Dormant,
        &[
            E::Acquire,
            E::Join,
            E::Started { generation_matches_and_demand: true },
            E::Acquire,
            E::Fault,
            E::Acquire,
            E::Release { lease_matches: true },
            E::Drain,
            E::Acquire,
            E::Stopped { release_confirmed: true },
            E::Acquire,
        ],
    );
    assert_eq!(
        seen,
        [
            S::Dormant,
            S::Starting,
            S::Starting,
            S::Ready,
            S::Ready,
            S::Degraded,
            S::Degraded,
            S::Degraded,
            S::Stopping,
            S::Stopping,
            S::Dormant,
            S::Starting
        ]
    );
}

#[test]
fn an_invalidated_start_disposes_only_the_old_result_and_a_stuck_stop_is_quarantined() {
    use RuntimeEvent as E;
    use RuntimeState as S;
    // A switch of account or engine generation fences the start; its late result is disposed of
    // without reviving the instance, and the stop finishes only when confirmed.
    let seen =
        walk(S::Starting, &[E::Invalidate, E::LateStarted, E::StopTimeout, E::Reconciled { release_confirmed: true }]);
    assert_eq!(seen, [S::Starting, S::Stopping, S::Stopping, S::Degraded, S::Dormant]);
    // A failed start notifies every waiter and the owner reconciles before the next acquire.
    let seen = walk(S::Starting, &[E::StartFailed, E::Drain, E::StopFailed, E::Reconciled { release_confirmed: true }]);
    assert_eq!(seen, [S::Starting, S::Degraded, S::Stopping, S::Degraded, S::Dormant]);
    // A late `Started` after a stop began is not a start.
    assert_eq!(
        step_runtime_state(S::Stopping, E::Started { generation_matches_and_demand: true }),
        Err(TransitionError::IllegalTransition {
            from: S::Stopping,
            event: E::Started { generation_matches_and_demand: true }
        })
    );
}

#[test]
fn each_policy_admits_exactly_its_designed_reasons() {
    let components: Components = serde_json::from_str(COMPONENTS).unwrap();
    assert_eq!(components.policies.len(), ActivationPolicy::ALL.len());
    for policy in ActivationPolicy::ALL {
        let designed: BTreeSet<ActivationReason> =
            components.policies[&format!("{policy:?}")].iter().map(|name| reason(name)).collect();
        for reason in ActivationReason::ALL {
            assert_eq!(policy.admits(reason), designed.contains(&reason), "{policy:?} {reason:?}");
        }
        assert_eq!(policy.reasons().len(), designed.len(), "{policy:?} lists no reason twice");
    }
    // Every reason is admitted by some policy: no reason is an unscoped background label.
    for reason in ActivationReason::ALL {
        assert!(ActivationPolicy::ALL.into_iter().any(|policy| policy.admits(reason)), "{reason:?}");
    }
}

fn trigger(id: &str) -> RequestId {
    RequestId::new(id).unwrap()
}

#[test]
fn an_activation_is_registered_only_for_a_reason_its_policy_admits() {
    for policy in ActivationPolicy::ALL {
        for reason in ActivationReason::ALL {
            let record =
                ActivationRecord::new(policy, reason, LifecycleScope::Application, trigger("req-1"), "mcp:github");
            if policy.admits(reason) {
                let record = record.unwrap();
                assert_eq!((record.policy, record.reason), (policy, reason));
            } else {
                assert_eq!(record, Err(ActivationError::NotAdmitted { policy, reason }));
            }
        }
    }
}

#[test]
fn an_activation_always_names_its_subject() {
    let on_demand = |subject: &str| {
        ActivationRecord::new(
            ActivationPolicy::OnDemand,
            ActivationReason::ToolInvocation,
            LifecycleScope::Session,
            trigger("req-1"),
            subject,
        )
    };
    for blank in ["", " ", "\t\n", "\u{3000}"] {
        assert_eq!(on_demand(blank), Err(ActivationError::MissingSubject), "{blank:?}");
    }
    assert_eq!(on_demand(" mcp:github\n").unwrap().subject, "mcp:github");
    assert_eq!(on_demand(" mcp:github\n"), on_demand("mcp:github"), "padding never makes a second subject");
}

#[test]
fn recoveries_of_different_services_or_triggers_never_collapse_into_one_background_label() {
    let recovery = |scope, trigger_id: &str, subject: &str| {
        ActivationRecord::new(
            ActivationPolicy::OnEvent,
            ActivationReason::Recovery,
            scope,
            trigger(trigger_id),
            subject,
        )
        .unwrap()
    };
    let plans = recovery(LifecycleScope::Application, "wake-1", "automation:plans");
    let github = recovery(LifecycleScope::Account, "reconnect-7", "mcp:github");
    assert_eq!((plans.policy, plans.reason), (github.policy, github.reason), "the reason alone cannot tell them apart");
    assert_eq!(
        (github.scope, github.trigger_id.as_str(), github.subject.as_str()),
        (LifecycleScope::Account, "reconnect-7", "mcp:github")
    );
    // Any one of scope, trigger and subject keeps two recoveries apart.
    let mut records = HashSet::new();
    for scope in [LifecycleScope::Application, LifecycleScope::Server] {
        for trigger_id in ["wake-1", "wake-2"] {
            for subject in ["automation:plans", "mcp:github"] {
                assert!(records.insert(recovery(scope, trigger_id, subject)), "{scope:?} {trigger_id} {subject}");
            }
        }
    }
    assert!(!records.insert(plans), "the same activation registered again is the same record");
}

#[test]
fn only_bootstrap_and_the_first_frame_block_it() {
    let components: Components = serde_json::from_str(COMPONENTS).unwrap();
    let blocking: Vec<String> = StartupPhase::ALL
        .into_iter()
        .filter(|phase| phase.blocks_first_frame())
        .map(|phase| format!("{phase:?}"))
        .collect();
    assert_eq!(blocking, components.blocking);
}

#[test]
fn a_prewarm_never_signs_in_sends_runs_a_tool_or_bills() {
    for reason in ActivationReason::ALL {
        assert_eq!(reason.permits_external_mutation_or_billing(), reason != ActivationReason::Prewarm, "{reason:?}");
    }
    // A prewarm is admitted only after the first frame, never on demand or on schedule.
    let admitting: Vec<ActivationPolicy> =
        ActivationPolicy::ALL.into_iter().filter(|policy| policy.admits(ActivationReason::Prewarm)).collect();
    assert_eq!(admitting, [ActivationPolicy::AfterFirstFrame]);
}

#[test]
fn six_scopes_of_which_only_the_four_lease_owners_hold_leases() {
    // Exhaustive on purpose: a new lease owner must be placed among the scopes.
    let scope_of = |owner: &LeaseOwner| match owner {
        LeaseOwner::Application => LifecycleScope::Application,
        LeaseOwner::Window { .. } => LifecycleScope::Window,
        LeaseOwner::Workspace { .. } => LifecycleScope::Workspace,
        LeaseOwner::Session { .. } => LifecycleScope::Session,
    };
    let owners = [
        LeaseOwner::Application,
        LeaseOwner::Window { id: crate::entities::WindowId::new(1) },
        LeaseOwner::Workspace { id: crate::entities::WorkspaceId::new("ws").unwrap() },
        LeaseOwner::Session { id: crate::entities::SessionId::new("s").unwrap() },
    ];
    assert!(owners.iter().all(|owner| scope_of(owner).owns_leases()));
    let owners: Vec<LifecycleScope> = LifecycleScope::ALL.into_iter().filter(|scope| scope.owns_leases()).collect();
    assert_eq!(
        owners,
        [LifecycleScope::Application, LifecycleScope::Window, LifecycleScope::Workspace, LifecycleScope::Session]
    );
    assert!(!LifecycleScope::Account.owns_leases() && !LifecycleScope::Server.owns_leases());
}

fn digest(byte: u8) -> ContentDigest {
    ContentDigest::new(crate::primitives::Sha256Digest::from_bytes([byte; 32]))
}

/// The design's example: an installed, enabled, authorized connector that is not running.
fn github() -> OrthogonalCapabilityState {
    OrthogonalCapabilityState {
        installation: InstallationState::Installed,
        activation: ActivationState::Enabled,
        authorization: AuthorizationState::Authorized,
        runtime: RuntimeState::Dormant,
        committed_digest: Some(digest(7)),
        loaded_digest: Some(digest(7)),
    }
}

#[test]
fn an_idle_reclaimed_connector_returns_to_dormant_keeping_its_grant_and_loaded_digest() {
    use RuntimeEvent as E;
    let dormant = github();
    assert!(!dormant.pending_reload() && !dormant.authorization.needs_check(), "dormant yet usable");
    let mut state = dormant;
    for event in [
        E::Acquire,
        E::Started { generation_matches_and_demand: true },
        E::Release { lease_matches: true },
        E::IdleExpired { still_idle: true },
        E::Stopped { release_confirmed: true },
    ] {
        state = state.step_runtime(event).unwrap().0;
        assert_eq!(state.authorization, AuthorizationState::Authorized, "{event:?}");
        assert_eq!(state.loaded_digest, dormant.loaded_digest, "{event:?}");
        assert!(!state.pending_reload(), "running or idling never makes a reload pending: {event:?}");
    }
    assert_eq!(state, dormant, "only the runtime dimension moved, and it is back");
    // Using it again reuses the valid grant.
    assert!(!state.authorization.needs_check());
    assert_eq!(state.step_runtime(E::Acquire).unwrap().0.runtime, RuntimeState::Starting);
}

#[test]
fn a_rejected_step_leaves_every_dimension_as_it_was() {
    let dormant = github();
    let before = dormant;
    let stopped = RuntimeEvent::Stopped { release_confirmed: true };
    assert_eq!(
        dormant.step_runtime(stopped),
        Err(TransitionError::IllegalTransition { from: RuntimeState::Dormant, event: stopped })
    );
    assert_eq!(dormant, before);
}

#[test]
fn a_revoked_grant_is_checked_again_and_only_a_new_commit_is_pending_reload() {
    let revoked = OrthogonalCapabilityState { authorization: AuthorizationState::Revoked, ..github() };
    assert!(revoked.authorization.needs_check());
    assert!(AuthorizationState::Required.needs_check() && !AuthorizationState::NotRequired.needs_check());
    let updated = OrthogonalCapabilityState { committed_digest: Some(digest(8)), ..github() };
    for runtime in RuntimeState::ALL {
        assert!(OrthogonalCapabilityState { runtime, ..updated }.pending_reload(), "{runtime:?}");
    }
    let never_loaded = OrthogonalCapabilityState { loaded_digest: None, ..github() };
    assert!(never_loaded.pending_reload(), "committed and not yet accepted by the engine");
    let not_installed = OrthogonalCapabilityState {
        installation: InstallationState::NotInstalled,
        committed_digest: None,
        loaded_digest: None,
        ..github()
    };
    assert!(!not_installed.pending_reload());
}
