//! Pure domain rules for settling interrupted package ledger operations and unfinished host-code
//! loads on startup or reopen (ADR-052, AC-14).
//!
//! Storage finds what was left behind on disk and in SQLite; this module decides what each left-over
//! means (undo, finish, or tell the host-code supervisor) without touching any file or database.

use codepuppy_contracts::entities::{InstallScope, PackageId};
use codepuppy_contracts::primitives::UtcTimestamp;

use crate::key::PackageKey;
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

/// A package the ledger holds back, as it is read back after a restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredQuarantine {
    pub package: PackageKey,
    pub reason: TripReason,
    pub tripped_at: UtcTimestamp,
    /// Crashes counted on its host plugin components so far.
    pub crash_count: u32,
}

/// What startup recovery tells the host-code supervisor and runtime after storage reads the ledger.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryDisposition {
    /// Quarantines to restore on the supervisor before publishing the recovered snapshot.
    pub restore_quarantines: Vec<(PackageKey, QuarantineState)>,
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
                item.package,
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

/// One live skill whose source file could not be read from disk during projection or commit.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UnreadableSkill {
    pub package_id: PackageId,
    pub scope: InstallScope,
    pub entry_id: String,
}

/// How the extensions domain settles a runtime-snapshot publication when storage reports
/// unreadable skill files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillPublishDecision {
    /// Every live skill was readable; publish the full snapshot and clear file-read quarantines.
    PublishAll,
    /// The package being installed or updated right now has unreadable skills; refuse that
    /// operation so the prior version stays in place.
    RefuseChange { entries: Vec<UnreadableSkill> },
    /// Publish every other readable package while excluding the unreadable skill entries and
    /// quarantining their packages under the existing quarantine state.
    PublishExcluding { quarantined: Vec<(PackageId, InstallScope)>, entries: Vec<UnreadableSkill> },
}

/// Pure domain rule: storage reports which live skills could not be read; the domain decides
/// whether to refuse an in-progress install/update of that package or publish every other
/// readable package while holding damaged ones in the existing quarantine state.
pub fn decide_skill_publication(
    unreadable: &[UnreadableSkill],
    changing_package: Option<(&PackageId, &InstallScope)>,
) -> SkillPublishDecision {
    if unreadable.is_empty() {
        return SkillPublishDecision::PublishAll;
    }
    if let Some((pkg_id, scope)) = changing_package {
        let own: Vec<UnreadableSkill> =
            unreadable.iter().filter(|item| item.package_id == *pkg_id && item.scope == *scope).cloned().collect();
        if !own.is_empty() {
            return SkillPublishDecision::RefuseChange { entries: own };
        }
    }
    let mut quarantined = Vec::new();
    for item in unreadable {
        let key = (item.package_id.clone(), item.scope.clone());
        if !quarantined.contains(&key) {
            quarantined.push(key);
        }
    }
    SkillPublishDecision::PublishExcluding { quarantined, entries: unreadable.to_vec() }
}

/// Effective quarantine state of `package`: either a persisted host-code crash quarantine from the
/// supervisor or a temporary file/limit-read quarantine (reusing [`QuarantineState::Tripped`] — no
/// second state). Clears automatically once `quarantined_skills` and `unreadable_limits` clear.
pub fn effective_quarantine(
    supervisor: QuarantineState,
    package: (&PackageId, &InstallScope),
    quarantined_skills: &[(PackageId, InstallScope)],
    unreadable_limits: bool,
    at: UtcTimestamp,
) -> QuarantineState {
    if matches!(supervisor, QuarantineState::Tripped { .. }) {
        return supervisor;
    }
    if unreadable_limits || quarantined_skills.iter().any(|(id, scope)| id == package.0 && scope == package.1) {
        return QuarantineState::Tripped { reason: TripReason::ImportCrash, tripped_at: at, attempts: 1 };
    }
    QuarantineState::Clear
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use codepuppy_contracts::entities::{EngineGeneration, HostCodeAttemptId};

    use super::*;
    use crate::supervisor::SupervisorPolicy;

    const AT: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_766_275_200_000);

    fn everywhere(id: &str) -> PackageKey {
        PackageKey { id: PackageId::new(id).unwrap(), scope: InstallScope::Global }
    }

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
        let pkg = everywhere("acme:plugin");
        let disposition = plan_startup_recovery(
            false,
            vec![StoredQuarantine {
                package: pkg.clone(),
                reason: TripReason::ImportCrash,
                tripped_at: AT,
                crash_count: 1,
            }],
            vec![BeginAttempt {
                attempt_id: HostCodeAttemptId::new("hca-1").unwrap(),
                package: pkg,
                generation: EngineGeneration::new(2),
                started_at: AT,
            }],
        );
        assert_eq!(disposition, RecoveryDisposition::default());
    }

    #[test]
    fn startup_recovery_restores_quarantines_publishes_and_quarantines_left_over_attempts() {
        let quarantined_pkg = everywhere("acme:tripped");
        let left_pkg = everywhere("acme:left");
        let attempt = BeginAttempt {
            attempt_id: HostCodeAttemptId::new("hca-left").unwrap(),
            package: left_pkg.clone(),
            generation: EngineGeneration::new(3),
            started_at: AT,
        };
        let disposition = plan_startup_recovery(
            true,
            vec![StoredQuarantine {
                package: quarantined_pkg.clone(),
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

    #[test]
    fn unreadable_skills_exclude_only_damaged_packages_except_during_their_own_change() {
        use codepuppy_contracts::entities::ProjectId;

        let a = PackageId::new("acme:alpha").unwrap();
        let c = PackageId::new("acme:gamma").unwrap();
        let project = InstallScope::Project { project_id: ProjectId::new("prj-1").unwrap() };
        let bad_a = UnreadableSkill {
            package_id: a.clone(),
            scope: InstallScope::Global,
            entry_id: String::from("skill:alpha"),
        };

        // 1. Readable set -> PublishAll.
        assert_eq!(decide_skill_publication(&[], Some((&c, &InstallScope::Global))), SkillPublishDecision::PublishAll);

        // 2. A is damaged while installing/updating C -> publish excluding A (quarantine A).
        assert_eq!(
            decide_skill_publication(std::slice::from_ref(&bad_a), Some((&c, &InstallScope::Global))),
            SkillPublishDecision::PublishExcluding {
                quarantined: vec![(a.clone(), InstallScope::Global)],
                entries: vec![bad_a.clone()],
            }
        );

        // 3. A itself is being installed/updated -> refuse A's change so prior version stays.
        assert_eq!(
            decide_skill_publication(std::slice::from_ref(&bad_a), Some((&a, &InstallScope::Global))),
            SkillPublishDecision::RefuseChange { entries: vec![bad_a.clone()] }
        );

        // 4. Different scope of A is unaffected when Global A is damaged.
        assert_eq!(
            decide_skill_publication(std::slice::from_ref(&bad_a), Some((&a, &project))),
            SkillPublishDecision::PublishExcluding {
                quarantined: vec![(a.clone(), InstallScope::Global)],
                entries: vec![bad_a],
            }
        );

        // 5. effective_quarantine reuses QuarantineState::Tripped for damaged scope/limits only and clears when fixed.
        let quarantined = [(a.clone(), InstallScope::Global)];
        assert!(matches!(
            effective_quarantine(QuarantineState::Clear, (&a, &InstallScope::Global), &quarantined, false, AT),
            QuarantineState::Tripped { .. }
        ));
        assert!(matches!(
            effective_quarantine(QuarantineState::Clear, (&a, &project), &[], true, AT),
            QuarantineState::Tripped { .. }
        ));
        assert_eq!(
            effective_quarantine(QuarantineState::Clear, (&a, &project), &quarantined, false, AT),
            QuarantineState::Clear
        );
        assert_eq!(
            effective_quarantine(QuarantineState::Clear, (&a, &InstallScope::Global), &[], false, AT),
            QuarantineState::Clear
        );
        let crash =
            QuarantineState::Tripped { reason: TripReason::RepeatedCrashThreshold, tripped_at: AT, attempts: 2 };
        assert_eq!(effective_quarantine(crash, (&a, &InstallScope::Global), &quarantined, true, AT), crash);
    }
}
