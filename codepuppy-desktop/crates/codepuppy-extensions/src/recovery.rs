//! Pure domain rules for settling interrupted package ledger operations and unfinished host-code
//! loads on startup or reopen (ADR-052, AC-14).
//!
//! Storage finds what was left behind on disk and in SQLite; this module decides what each left-over
//! means (undo, finish, or tell the host-code supervisor) without touching any file or database.

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::UtcTimestamp;

use crate::supervisor::{BeginAttempt, HostCodeSupervisor, QuarantineState, SupervisorEvent, TripReason};

/// State of an incomplete transaction row discovered by ledger recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IncompleteTxState {
    /// Staged before SQLite commit: none of its rows became visible.
    Prepared,
    /// Committed in SQLite, but its post-commit projections or sweep were not finished yet.
    Committed { runtime_snapshot: bool, collect_garbage: bool },
}

/// What an incomplete transaction left behind by a prior process means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LeftOverAction {
    /// Undo the staged transaction (remove staged files/secrets and mark it aborted).
    Undo,
    /// Finish the committed transaction (republish projections if owed, mark done, sweep old files).
    Finish { republish: bool, sweep: bool },
}

/// Decides what an incomplete transaction from a broken-off install, change, or removal means.
pub const fn decide_left_over_tx(state: IncompleteTxState) -> LeftOverAction {
    match state {
        IncompleteTxState::Prepared => LeftOverAction::Undo,
        IncompleteTxState::Committed { runtime_snapshot, collect_garbage } => {
            LeftOverAction::Finish { republish: runtime_snapshot, sweep: collect_garbage }
        }
    }
}

/// One persisted quarantine row found on startup, independent of storage record types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredQuarantine {
    pub package_id: PackageId,
    pub reason: TripReason,
    pub tripped_at: UtcTimestamp,
    pub crash_count: u32,
}

/// What startup recovery tells the host-code supervisor and runtime after storage reads the ledger.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryDisposition {
    /// Quarantines to restore on the supervisor before publishing the recovered snapshot.
    pub restore_quarantines: Vec<(PackageId, QuarantineState)>,
    /// Host-code load attempts left under way by the prior process: fail & quarantine via supervisor.
    pub tell_left_under_way: Vec<BeginAttempt>,
    /// Whether startup must publish the recovered runtime snapshot before settling pending commits.
    pub publish_snapshot: bool,
}

/// Decides what recovery must restore, publish, and tell the supervisor from the rows storage found.
pub fn plan_startup_recovery(
    startup: bool,
    quarantined: Vec<StoredQuarantine>,
    left_attempts: Vec<BeginAttempt>,
) -> RecoveryDisposition {
    if !startup {
        return RecoveryDisposition::default();
    }
    let restore_quarantines = quarantined
        .into_iter()
        .map(|item| {
            (
                item.package_id,
                QuarantineState::Tripped {
                    reason: item.reason,
                    tripped_at: item.tripped_at,
                    attempts: item.crash_count,
                },
            )
        })
        .collect();
    RecoveryDisposition { restore_quarantines, tell_left_under_way: left_attempts, publish_snapshot: true }
}

/// Tells `supervisor` about every host-code load attempt left under way by the prior run, returning
/// the resulting supervisor events to persist.
pub fn settle_left_over_attempts(
    supervisor: &mut HostCodeSupervisor,
    left: Vec<BeginAttempt>,
    now: UtcTimestamp,
) -> Vec<SupervisorEvent> {
    if left.is_empty() {
        return Vec::new();
    }
    supervisor.left_under_way(left, now)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use codepuppy_contracts::entities::{EngineGeneration, HostCodeAttemptId};

    use super::*;
    use crate::supervisor::SupervisorPolicy;

    const AT: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_766_275_200_000);

    #[test]
    fn incomplete_tx_decisions_separate_undo_from_finish_and_sweep() {
        assert_eq!(decide_left_over_tx(IncompleteTxState::Prepared), LeftOverAction::Undo);
        assert_eq!(
            decide_left_over_tx(IncompleteTxState::Committed { runtime_snapshot: true, collect_garbage: true }),
            LeftOverAction::Finish { republish: true, sweep: true }
        );
        assert_eq!(
            decide_left_over_tx(IncompleteTxState::Committed { runtime_snapshot: true, collect_garbage: false }),
            LeftOverAction::Finish { republish: true, sweep: false }
        );
        assert_eq!(
            decide_left_over_tx(IncompleteTxState::Committed { runtime_snapshot: false, collect_garbage: false }),
            LeftOverAction::Finish { republish: false, sweep: false }
        );
    }

    #[test]
    fn non_startup_recovery_defers_quarantine_restore_and_snapshot_publish() {
        let pkg = PackageId::new("acme:plugin").unwrap();
        let disposition = plan_startup_recovery(
            false,
            vec![StoredQuarantine {
                package_id: pkg.clone(),
                reason: TripReason::ImportCrash,
                tripped_at: AT,
                crash_count: 1,
            }],
            vec![BeginAttempt {
                attempt_id: HostCodeAttemptId::new("hca-1").unwrap(),
                package_id: pkg,
                generation: EngineGeneration::new(2),
                started_at: AT,
            }],
        );
        assert_eq!(disposition, RecoveryDisposition::default());
    }

    #[test]
    fn startup_recovery_restores_quarantines_publishes_and_quarantines_left_over_attempts() {
        let quarantined_pkg = PackageId::new("acme:tripped").unwrap();
        let left_pkg = PackageId::new("acme:left").unwrap();
        let attempt = BeginAttempt {
            attempt_id: HostCodeAttemptId::new("hca-left").unwrap(),
            package_id: left_pkg.clone(),
            generation: EngineGeneration::new(3),
            started_at: AT,
        };
        let disposition = plan_startup_recovery(
            true,
            vec![StoredQuarantine {
                package_id: quarantined_pkg.clone(),
                reason: TripReason::RepeatedCrashThreshold,
                tripped_at: AT,
                crash_count: 2,
            }],
            vec![attempt.clone()],
        );
        assert!(disposition.publish_snapshot);
        assert_eq!(
            disposition.restore_quarantines,
            vec![(
                quarantined_pkg.clone(),
                QuarantineState::Tripped { reason: TripReason::RepeatedCrashThreshold, tripped_at: AT, attempts: 2 },
            )]
        );
        assert_eq!(disposition.tell_left_under_way, vec![attempt]);

        let mut supervisor =
            HostCodeSupervisor::new(SupervisorPolicy::default()).with_quarantines(disposition.restore_quarantines);
        assert!(matches!(supervisor.quarantine_state(&quarantined_pkg), QuarantineState::Tripped { .. }));

        let events = settle_left_over_attempts(&mut supervisor, disposition.tell_left_under_way, AT);
        assert!(events.iter().any(|e| matches!(
            e,
            SupervisorEvent::PackageQuarantined {
                package,
                state: QuarantineState::Tripped { reason: TripReason::IncompleteStart, .. }
            } if *package == left_pkg
        )));
        assert!(matches!(
            supervisor.quarantine_state(&left_pkg),
            QuarantineState::Tripped { reason: TripReason::IncompleteStart, .. }
        ));
    }
}
