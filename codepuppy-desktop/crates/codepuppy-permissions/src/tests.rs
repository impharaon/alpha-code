//! R4: a decision is on record before anything is saved for it, and what it allows for good is saved before the single
//! `once` reply; a failed save never releases the engine and leaves nothing in force; replays of one decision call no
//! port twice; fences and fingerprints are checked before any side effect.

use std::sync::Mutex;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration, PartId, ProjectId, SessionId};
use codepuppy_contracts::ports::ManualClock;
use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest, UtcTimestamp};

use super::*;
use crate::directory_fence::{DirectoryStat, DirectoryStatFailure, FenceGrantFailure};
use crate::partitions::partitions_of;
use crate::rules::{CapabilityGrant, CapabilityRule, CapabilityRulesDocument, SHELL_ACTION, SavedAt};

pub(crate) mod support;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Fault {
    #[default]
    None,
    PersistDefinite,
    /// It is on the disk, and nobody could confirm that.
    PersistAmbiguous,
    /// So it is, and it cannot be taken back either.
    PersistAmbiguousAndStuck,
    ReplyAmbiguous,
    RejectAmbiguous,
    RejectDefinite,
    /// The engine knows the request no more, whatever it is answered.
    NobodyWaits,
    RecordFailed,
}

/// Records every port call in order, and keeps the rules that are saved.
#[derive(Default)]
pub(crate) struct Recorder {
    pub(crate) calls: Mutex<Vec<String>>,
    pub(crate) fault: Mutex<Fault>,
    rules: Mutex<CapabilityRulesDocument>,
    /// How far the answer reaches that is written down next.
    planned: Mutex<Option<ApprovalScope>>,
    /// The decisions that are on record.
    journal: Mutex<UnconfirmedDecisions>,
}

impl Recorder {
    pub(crate) fn with(fault: Fault) -> Self {
        Self { fault: Mutex::new(fault), ..Self::default() }
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    pub(crate) fn heal(&self) {
        *self.fault.lock().unwrap() = Fault::None;
    }

    fn becomes(&self, fault: Fault) {
        *self.fault.lock().unwrap() = fault;
    }

    /// Whether a rule is saved for `scope`.
    fn remembers(&self, scope: &ApprovalScope) -> bool {
        !self.rules.lock().unwrap().grants_in(&partitions_of(scope, None, None)).is_empty()
    }
}

impl Ports for Recorder {
    fn plan_policy(
        &self,
        scope: &ApprovalScope,
        fingerprint: &PermissionFingerprint,
    ) -> Result<PolicyWriteDelta, StorageFailure> {
        *self.planned.lock().unwrap() = Some(scope.clone());
        let rule = CapabilityRule::from(CapabilityGrant {
            action: SHELL_ACTION.to_owned(),
            resource: format!("run {fingerprint:?}"),
            exact: true,
            saved_at: SavedAt::from_utc(clock().now_utc()),
        });
        let capability_rules = self.rules.lock().unwrap().needs(&partitions_of(scope, None, None), &[rule]).unwrap();
        Ok(PolicyWriteDelta { capability_rules, ..PolicyWriteDelta::default() })
    }

    fn persist_policy(&self, delta: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>> {
        let scope = self.planned.lock().unwrap().clone().unwrap();
        self.calls.lock().unwrap().push(format!("persist:{scope:?}"));
        let fault = *self.fault.lock().unwrap();
        if fault == Fault::PersistDefinite {
            return Err(MutationFailure::definite(StorageFailure::StorageFull));
        }
        self.rules.lock().unwrap().add(&delta.capability_rules).unwrap();
        if matches!(fault, Fault::PersistAmbiguous | Fault::PersistAmbiguousAndStuck) {
            return Err(MutationFailure::Ambiguous {
                correlation_id: String::from("policy"),
                cause: AmbiguousCause::DurabilityUnconfirmed,
            });
        }
        Ok(())
    }

    fn rollback_persisted_policy(&self, delta: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>> {
        self.calls.lock().unwrap().push(String::from("rollback"));
        if *self.fault.lock().unwrap() == Fault::PersistAmbiguousAndStuck {
            return Err(MutationFailure::definite(StorageFailure::StorageFull));
        }
        self.rules.lock().unwrap().rollback_added(&delta.capability_rules);
        Ok(())
    }

    fn reply_once(&self, request: &ApprovalRequestId, _fence: &EpochFence) -> Result<(), MutationFailure<DomainError>> {
        self.calls.lock().unwrap().push(format!("once:{}", request.as_str()));
        match *self.fault.lock().unwrap() {
            Fault::ReplyAmbiguous => Err(MutationFailure::Ambiguous {
                correlation_id: String::from("reply"),
                cause: AmbiguousCause::Timeout,
            }),
            Fault::NobodyWaits => Err(MutationFailure::definite(DomainError::UnknownRequest)),
            _ => Ok(()),
        }
    }

    fn reply_reject(
        &self,
        request: &ApprovalRequestId,
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<DomainError>> {
        self.calls.lock().unwrap().push(format!("reject:{}", request.as_str()));
        match *self.fault.lock().unwrap() {
            Fault::RejectAmbiguous => Err(MutationFailure::Ambiguous {
                correlation_id: String::from("reject"),
                cause: AmbiguousCause::Timeout,
            }),
            Fault::RejectDefinite => Err(MutationFailure::definite(DomainError::ReplyRefused)),
            Fault::NobodyWaits => Err(MutationFailure::definite(DomainError::UnknownRequest)),
            _ => Ok(()),
        }
    }

    fn look(&self) -> DecisionsOnDisk {
        DecisionsOnDisk { read: self.journal.lock().unwrap().clone(), is_closed: false }
    }

    fn record_decision_state(&self, decisions: &UnconfirmedDecisions) -> Result<(), MutationFailure<StorageFailure>> {
        let mut known = self.journal.lock().unwrap();
        let new = decisions.iter().filter(|(request, made)| known.get(request) != Some(made));
        let new =
            new.map(|(request, made)| (if made.decision.allows.is_some() { "awaiting" } else { "rejecting" }, request));
        let gone = known.keys().filter(|request| !decisions.contains_key(request)).map(|request| ("cleared", request));
        let changes = new.chain(gone).map(|(label, request)| format!("{label}:{}", request.as_str()));
        self.calls.lock().unwrap().extend(changes);
        if *self.fault.lock().unwrap() == Fault::RecordFailed {
            return Err(MutationFailure::definite(StorageFailure::StorageFull));
        }
        known.clone_from(decisions);
        Ok(())
    }
}

/// The fence of a request that is about no folder: nobody asks for anything of it.
struct NoFolders;

impl DirectoryApprovalPorts for NoFolders {
    fn restat(&self, _: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
        Err(DirectoryStatFailure::Missing)
    }
    fn grant_fence_directories(
        &self,
        _: &[codepuppy_contracts::entities::CanonicalDirectory],
        _: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        Err(MutationFailure::definite(FenceGrantFailure::NoFence))
    }
    fn revoke_fence_directories(
        &self,
        _: &[codepuppy_contracts::entities::CanonicalDirectory],
        _: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        Err(MutationFailure::definite(FenceGrantFailure::NoFence))
    }
}

/// Port calls without the durable decision-state records.
pub(crate) fn engine_calls(ports: &Recorder) -> Vec<String> {
    ports
        .calls()
        .into_iter()
        .filter(|call| !["awaiting:", "rejecting:", "cleared:"].iter().any(|prefix| call.starts_with(prefix)))
        .collect()
}

pub(crate) fn fence(epoch: u64) -> EpochFence {
    EpochFence {
        account_epoch: AccountEpoch::new(epoch),
        engine_generation: EngineGeneration::new(2),
        workspace_id: None,
    }
}

pub(crate) fn request(id: &str) -> ApprovalRequestId {
    ApprovalRequestId::new(id).unwrap()
}

pub(crate) fn decision(id: &str) -> DecisionId {
    DecisionId::new(id).unwrap()
}

/// The user refuses `per_1`.
pub(crate) fn refusal() -> Command {
    Command::Reject { request: request("per_1"), decision: decision("dec_no"), fence: fence(1) }
}

pub(crate) fn fingerprint(byte: u8) -> PermissionFingerprint {
    PermissionFingerprint::new(Sha256Digest::from_bytes([byte; 32]))
}

pub(crate) fn project() -> ApprovalScope {
    ApprovalScope::Project { project_id: ProjectId::new("prj_1").unwrap(), workspace_key: String::from("ws") }
}

pub(crate) fn clock() -> ManualClock {
    ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_700_000_000_000))
}

/// A service with request `per_1` shown at fingerprint `1`.
fn shown(ports: &Recorder, clock: &ManualClock) -> PermissionsService {
    let mut service = PermissionsService::new(fence(1));
    service
        .handle(
            Command::Asked {
                request: request("per_1"),
                fingerprint: fingerprint(1),
                fence: fence(1),
                kind: RequestKind::Generic,
            },
            ports,
            clock,
        )
        .unwrap();
    service
}

fn decide(
    service: &mut PermissionsService,
    ports: &Recorder,
    clock: &ManualClock,
    scope: ApprovalScope,
    id: &str,
) -> Result<Option<ApprovalReceipt>, DomainError> {
    let command = Command::Decide {
        request: request("per_1"),
        decision: decision(id),
        fingerprint: fingerprint(1),
        scope,
        fence: fence(1),
    };
    service.handle(command, ports, clock)
}

/// One order for every decision: it is on record, then it is saved for good, then the engine hears of it. A rule that
/// was saved before its decision could be recorded stayed in force for a request nobody had answered.
#[test]
fn a_decision_is_on_record_then_saved_for_good_then_replied_once() {
    let full = Recorder::default();
    let full_clock = clock();
    let mut full_service = shown(&full, &full_clock);
    decide(&mut full_service, &full, &full_clock, project(), "dec_0").unwrap();
    let labels: Vec<String> = full.calls().iter().map(|call| call.split(':').next().unwrap().to_owned()).collect();
    assert_eq!(labels, ["awaiting", "persist", "once", "cleared"]);

    for scope in [project(), ApprovalScope::User] {
        let (ports, clock) = (Recorder::default(), clock());
        let mut service = shown(&ports, &clock);
        let receipt = decide(&mut service, &ports, &clock, scope.clone(), "dec_1").unwrap().unwrap();
        assert_eq!(engine_calls(&ports), [format!("persist:{scope:?}"), String::from("once:per_1")]);
        assert_eq!((receipt.scope, receipt.decided_at), (scope, clock.now_utc()));
        assert!(service.snapshot().pending.is_empty());
        assert_eq!(service.snapshot().receipts.len(), 1);
    }
}

#[test]
fn once_and_session_scopes_reply_without_touching_the_policy() {
    for scope in [ApprovalScope::Once, ApprovalScope::Session] {
        let (ports, clock) = (Recorder::default(), clock());
        let mut service = shown(&ports, &clock);
        decide(&mut service, &ports, &clock, scope, "dec_1").unwrap();
        assert_eq!(engine_calls(&ports), ["once:per_1"]);
    }
}

#[test]
fn a_failed_save_never_releases_the_engine_leaves_nothing_in_force_and_a_retry_saves_again_first() {
    let persist = format!("persist:{:?}", project());
    let rollback = String::from("rollback");
    for (fault, undone) in [(Fault::PersistDefinite, vec![]), (Fault::PersistAmbiguous, vec![rollback])] {
        let (ports, clock) = (Recorder::with(fault), clock());
        let mut service = shown(&ports, &clock);
        assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Err(DomainError::SaveFailed));
        let mut expected = [vec![persist.clone()], undone].concat();
        assert_eq!(engine_calls(&ports), expected, "{fault:?}: no reply after a failed save");
        assert!(!ports.remembers(&project()), "{fault:?}: what the card calls not saved is not in force");
        assert_eq!(ports.calls().last().map(String::as_str), Some("cleared:per_1"), "{fault:?}");
        assert!(service.snapshot().receipts.is_empty() && service.snapshot().changes.is_empty());
        assert!(service.snapshot().pending.contains_key(&request("per_1")), "the request stays decidable");
        ports.heal();
        decide(&mut service, &ports, &clock, project(), "dec_1").unwrap();
        expected.extend([persist.clone(), String::from("once:per_1")]);
        assert_eq!(engine_calls(&ports), expected, "{fault:?}");
        assert!(ports.remembers(&project()));
    }

    // It is on the disk and cannot be taken back: it stays on record, and with it the record of the decision. A
    // refusal or a narrower answer takes it back first; the same answer goes on from what is there.
    let answers: [(Option<ApprovalScope>, &[&str]); 3] = [
        (None, &["rollback", "rejecting:per_1", "reject:per_1", "cleared:per_1"]),
        (Some(ApprovalScope::Once), &["rollback", "awaiting:per_1", "once:per_1", "cleared:per_1"]),
        (Some(project()), &["awaiting:per_1", "persist", "once:per_1", "cleared:per_1"]),
    ];
    for (answer, calls) in answers {
        let (ports, clock) = (Recorder::with(Fault::PersistAmbiguousAndStuck), clock());
        let mut service = shown(&ports, &clock);
        assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Err(DomainError::SaveFailed));
        assert_eq!(ports.calls(), [String::from("awaiting:per_1"), persist.clone(), String::from("rollback")]);
        assert!(ports.remembers(&project()) && !service.snapshot().changes.is_empty());
        assert_eq!(service.handle(refusal(), &ports, &clock), Err(DomainError::SaveFailed), "it still stands");
        ports.heal();
        let before = ports.calls().len();
        match answer.clone() {
            Some(scope) => decide(&mut service, &ports, &clock, scope, "dec_2").map(drop).unwrap(),
            None => service.handle(refusal(), &ports, &clock).map(drop).unwrap(),
        }
        let made: Vec<_> = ports.calls().into_iter().skip(before).collect();
        let made: Vec<_> = made.iter().map(|call| if *call == persist { "persist" } else { call }).collect();
        assert_eq!(made, calls, "{answer:?}");
        assert_eq!(ports.remembers(&project()), answer == Some(project()), "{answer:?}");
        assert!(service.snapshot().changes.is_empty(), "{answer:?}");
    }

    // The decision could not be put on record: nothing was saved for it.
    let (ports, clock) = (Recorder::with(Fault::RecordFailed), clock());
    let mut service = shown(&ports, &clock);
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Err(DomainError::SaveFailed));
    assert_eq!((ports.calls(), ports.remembers(&project())), (vec![String::from("awaiting:per_1")], false));
}

/// Two cards for one command. What the engine took of either stays, whoever wrote it down.
#[test]
fn what_another_answer_confirmed_or_may_still_confirm_is_not_taken_back_with_this_one() {
    let both = |ports: &Recorder, clock: &ManualClock| {
        let mut service = shown(ports, clock);
        let second = Command::Asked {
            request: request("per_2"),
            fingerprint: fingerprint(1),
            fence: fence(1),
            kind: RequestKind::Generic,
        };
        service.handle(second, ports, clock).unwrap();
        service
    };
    let second = |id: &str| Command::Decide {
        request: request("per_2"),
        decision: decision(id),
        fingerprint: fingerprint(1),
        scope: project(),
        fence: fence(1),
    };

    // The first could not be taken back, then the second was allowed for good.
    let (ports, clock) = (Recorder::with(Fault::PersistAmbiguousAndStuck), clock());
    let mut service = both(&ports, &clock);
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Err(DomainError::SaveFailed));
    ports.heal();
    service.handle(second("dec_2"), &ports, &clock).unwrap();
    service.handle(refusal(), &ports, &clock).unwrap();
    assert!(ports.remembers(&project()), "what the second card allowed for good stays: {:?}", ports.calls());

    // The replies to both are lost. The first is over, and the engine took none; of the second it is found out later.
    for was_taken in [true, false] {
        let (ports, clock) = (Recorder::with(Fault::ReplyAmbiguous), self::clock());
        let mut service = both(&ports, &clock);
        assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Err(DomainError::ReplyUnconfirmed));
        assert_eq!(service.handle(second("dec_2"), &ports, &clock), Err(DomainError::ReplyUnconfirmed));
        for (over, was_taken) in [(request("per_1"), false), (request("per_2"), was_taken)] {
            service.withdraw(&over, None);
            assert!(service.is_in_doubt(&over) && ports.remembers(&project()), "nothing is known of it yet");
            service.withdraw(&over, Some(was_taken));
            service.settle_ended(&ports, &NoFolders);
        }
        assert_eq!(ports.remembers(&project()), was_taken);
        assert!(service.snapshot().changes.is_empty());
    }
}

#[test]
fn replaying_a_decision_returns_its_receipt_without_any_port_call() {
    let (ports, clock) = (Recorder::default(), clock());
    let mut service = shown(&ports, &clock);
    let first = decide(&mut service, &ports, &clock, project(), "dec_1").unwrap();
    clock.advance_millis(5_000);
    let replay = decide(&mut service, &ports, &clock, project(), "dec_1").unwrap();
    assert_eq!(replay, first, "the original receipt, not a new one");
    assert_eq!(engine_calls(&ports).len(), 2, "persist and once ran exactly once");
    // A different decision for the already-answered request is unknown, not a second reply.
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_2"), Err(DomainError::UnknownRequest));
    assert_eq!(engine_calls(&ports).len(), 2);
}

#[test]
fn stale_fences_and_changed_fingerprints_are_refused_before_any_side_effect() {
    let (ports, clock) = (Recorder::default(), clock());
    let mut service = shown(&ports, &clock);
    let stale = Command::Decide {
        request: request("per_1"),
        decision: decision("dec_1"),
        fingerprint: fingerprint(1),
        scope: project(),
        fence: fence(0),
    };
    assert_eq!(service.handle(stale, &ports, &clock), Err(DomainError::StaleFence));
    let changed = Command::Decide {
        request: request("per_1"),
        decision: decision("dec_1"),
        fingerprint: fingerprint(9),
        scope: project(),
        fence: fence(1),
    };
    assert_eq!(service.handle(changed, &ports, &clock), Err(DomainError::FingerprintMismatch));
    let unknown = Command::Decide {
        request: request("per_9"),
        decision: decision("dec_1"),
        fingerprint: fingerprint(1),
        scope: ApprovalScope::Once,
        fence: fence(1),
    };
    assert_eq!(service.handle(unknown, &ports, &clock), Err(DomainError::UnknownRequest));
    assert!(engine_calls(&ports).is_empty());
    // A new account epoch drops what was shown under the old one.
    service.handle(Command::FenceAdvanced(fence(2)), &ports, &clock).unwrap();
    assert!(service.snapshot().pending.is_empty());
    assert_eq!(decide(&mut service, &ports, &clock, ApprovalScope::Once, "dec_1"), Err(DomainError::StaleFence));
    assert!(engine_calls(&ports).is_empty());
}

#[test]
fn an_unconfirmed_reply_quarantines_the_request_until_the_same_decision_settles() {
    let (ports, clock) = (Recorder::with(Fault::ReplyAmbiguous), clock());
    let mut service = shown(&ports, &clock);
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Err(DomainError::ReplyUnconfirmed));
    assert!(service.snapshot().receipts.is_empty());
    let awaiting = service.snapshot().unconfirmed(&request("per_1")).unwrap().decision.clone();
    assert_eq!((awaiting.id, awaiting.allows), (decision("dec_1"), Some(project())));
    // The decision was recorded before the reply could reach the engine.
    let calls = ports.calls();
    assert_eq!(calls, [String::from("awaiting:per_1"), format!("persist:{:?}", project()), String::from("once:per_1")]);

    // A conflicting decision, scope, fingerprint or a rejection is refused without a port call.
    let calls = ports.calls().len();
    assert_eq!(service.handle(refusal(), &ports, &clock), Err(DomainError::DecisionPendingReconciliation));
    assert_eq!(
        decide(&mut service, &ports, &clock, project(), "dec_2"),
        Err(DomainError::DecisionPendingReconciliation)
    );
    assert_eq!(
        decide(&mut service, &ports, &clock, ApprovalScope::Once, "dec_1"),
        Err(DomainError::DecisionPendingReconciliation)
    );
    let other_fingerprint = Command::Decide {
        request: request("per_1"),
        decision: decision("dec_1"),
        fingerprint: fingerprint(9),
        scope: project(),
        fence: fence(1),
    };
    assert_eq!(service.handle(other_fingerprint, &ports, &clock), Err(DomainError::DecisionPendingReconciliation));
    assert_eq!(ports.calls().len(), calls);

    // Replaying the same decision reconciles: no second policy write, one more `once`, settled.
    ports.heal();
    let receipt = decide(&mut service, &ports, &clock, project(), "dec_1").unwrap().unwrap();
    assert_eq!(receipt.decision_id, decision("dec_1"));
    assert!(service.snapshot().changes.is_empty() && service.snapshot().pending.is_empty());
    assert_eq!(&ports.calls()[calls..], ["once:per_1", "cleared:per_1"]);
    assert_eq!(engine_calls(&ports).iter().filter(|call| call.starts_with("persist:")).count(), 1);
    // Further replays return the receipt without any port call.
    let after = ports.calls().len();
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Ok(Some(receipt)));
    assert_eq!(ports.calls().len(), after);
}

#[test]
fn an_unconfirmed_rejection_is_recorded_and_only_its_replay_settles_the_request() {
    let (ports, clock) = (Recorder::with(Fault::RejectAmbiguous), clock());
    let mut service = shown(&ports, &clock);
    let reject = refusal;
    assert_eq!(service.handle(reject(), &ports, &clock), Err(DomainError::ReplyUnconfirmed));
    // The rejection is recorded before the reply can reach the engine: a restart still refuses an approval.
    assert_eq!(ports.calls(), ["rejecting:per_1", "reject:per_1"]);
    let awaiting = service.snapshot().unconfirmed(&request("per_1")).unwrap().decision.clone();
    let made = Decision { id: decision("dec_no"), allows: None, fingerprint: fingerprint(1), fence: fence(1) };
    assert_eq!(awaiting, made);

    // The rejection may already have reached the engine: no approval is accepted meanwhile,
    // whatever its scope, and nothing reaches a port.
    for scope in [ApprovalScope::Once, project()] {
        assert_eq!(
            decide(&mut service, &ports, &clock, scope, "dec_1"),
            Err(DomainError::DecisionPendingReconciliation)
        );
    }
    assert_eq!(ports.calls().len(), 2);

    // Replaying the rejection settles the request.
    ports.heal();
    service.handle(reject(), &ports, &clock).unwrap();
    assert_eq!(&ports.calls()[2..], ["reject:per_1", "cleared:per_1"]);
    assert!(service.snapshot().changes.is_empty() && service.snapshot().pending.is_empty());
    assert_eq!(service.handle(reject(), &ports, &clock), Err(DomainError::UnknownRequest));
    assert_eq!(decide(&mut service, &ports, &clock, ApprovalScope::Once, "dec_1"), Err(DomainError::UnknownRequest));
    assert_eq!(engine_calls(&ports), ["reject:per_1", "reject:per_1"], "no approval ever reached the engine");

    // A replay the engine refuses ends the wait; a confirmed rejection clears its write-ahead record.
    let (ports, clock) = (Recorder::with(Fault::RejectAmbiguous), self::clock());
    let mut service = shown(&ports, &clock);
    assert_eq!(service.handle(reject(), &ports, &clock), Err(DomainError::ReplyUnconfirmed));
    *ports.fault.lock().unwrap() = Fault::RejectDefinite;
    assert_eq!(service.handle(reject(), &ports, &clock), Err(DomainError::ReplyRefused));
    assert_eq!(ports.calls(), ["rejecting:per_1", "reject:per_1", "reject:per_1", "cleared:per_1"]);
    assert!(service.snapshot().changes.is_empty());
    let (ports, clock) = (Recorder::default(), self::clock());
    let mut service = shown(&ports, &clock);
    service.handle(reject(), &ports, &clock).unwrap();
    assert_eq!(ports.calls(), ["rejecting:per_1", "reject:per_1", "cleared:per_1"]);

    // A new identity ends an unconfirmed rejection too.
    let (ports, clock) = (Recorder::with(Fault::RejectAmbiguous), self::clock());
    let mut service = shown(&ports, &clock);
    assert_eq!(service.handle(reject(), &ports, &clock), Err(DomainError::ReplyUnconfirmed));
    service.handle(Command::FenceAdvanced(fence(2)), &ports, &clock).unwrap();
    assert!(service.snapshot().changes.is_empty());
    assert_eq!(ports.calls().last().map(String::as_str), Some("cleared:per_1"));
}

/// An engine that stops a call says nothing of the question the call had asked. The press on its card is the first to
/// hear: the request is over, or its card stays for good and every press on it fails.
#[test]
fn an_answer_nobody_waits_for_ends_the_request_and_takes_back_what_was_saved_for_it() {
    for (scope, before) in [(Some(ApprovalScope::Once), 0), (Some(project()), 1), (None, 0)] {
        let (ports, clock) = (Recorder::with(Fault::NobodyWaits), clock());
        let mut service = shown(&ports, &clock);
        let answered = match scope.clone() {
            Some(scope) => decide(&mut service, &ports, &clock, scope, "dec_1"),
            None => service.handle(refusal(), &ports, &clock),
        };
        assert_eq!(answered, Err(DomainError::UnknownRequest), "{scope:?}");
        assert_eq!(service.snapshot(), &Snapshot::default(), "{scope:?}: nothing of it is left");
        let taken_back = ports.calls().iter().filter(|call| *call == "rollback").count();
        assert_eq!((taken_back, ports.remembers(&project())), (before, false), "{scope:?}");
        assert!(ports.calls().contains(&String::from("cleared:per_1")), "{scope:?}: {:?}", ports.calls());
    }

    // The first reply was not confirmed, and nobody waits by the second. The rule is neither kept nor taken back before the
    // engine says whether the first arrived or the deadline passed.
    for was_taken in [true, false] {
        let (ports, clock) = (Recorder::with(Fault::ReplyAmbiguous), clock());
        let mut service = shown(&ports, &clock);
        assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Err(DomainError::ReplyUnconfirmed));
        ports.becomes(Fault::NobodyWaits);
        assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Err(DomainError::UnknownRequest));
        assert!(service.snapshot().pending.is_empty(), "there is nothing left to answer");
        assert!(!service.settle_ended(&ports, &NoFolders), "it is in doubt: neither kept nor taken back");
        assert!(service.is_in_doubt(&request("per_1")) && ports.remembers(&project()));
        service.withdraw(&request("per_1"), Some(was_taken));
        assert!(service.snapshot().has_leftovers(), "the disk has not heard it");
        assert_eq!(service.settle_ended(&ports, &NoFolders), !was_taken);
        assert_eq!((ports.remembers(&project()), ports.journal.lock().unwrap().len()), (was_taken, 0));
        assert_eq!(service.snapshot(), &Snapshot::default());
    }
}

/// The engine takes the answer or does not, and nobody hears it. What it says in the end counts, also after its call was
/// carried out. When it is gone without a word a call that was carried out says that it took it, here and in the next run,
/// which knows only what the disk has. A refusal is on the disk even where the rule cannot be taken back yet.
#[test]
fn a_call_that_was_carried_out_speaks_for_an_engine_that_is_gone_without_a_word() {
    let (session, call) = (SessionId::new("ses_1").unwrap(), PartId::new("tool:call_1").unwrap());
    for has_run in [false, true] {
        for word in [None, Some(true), Some(false)] {
            for (is_next_run, is_stuck) in [(false, false), (true, false), (true, true)] {
                let (ports, clock) = (Recorder::with(Fault::ReplyAmbiguous), clock());
                let mut service = shown(&ports, &clock);
                assert_eq!(
                    decide(&mut service, &ports, &clock, project(), "dec_1"),
                    Err(DomainError::ReplyUnconfirmed)
                );
                service.is_asked_by(&request("per_1"), &session, Some(&call));
                service.withdraw(&request("per_1"), None);
                let told = service.carried_out(|from, asked| has_run && (from, asked) == (&session, &call));
                assert_eq!(told, has_run);
                assert!(!service.carried_out(|_, _| has_run), "it is known");
                assert!(!service.settle_ended(&ports, &NoFolders), "that engine may still say it");
                let is_on_disk = ports.journal.lock().unwrap()[&request("per_1")].is_carried_out;
                assert_eq!((is_on_disk, ports.remembers(&project())), (has_run, true));

                if is_stuck {
                    ports.becomes(Fault::PersistAmbiguousAndStuck);
                }
                if word.is_some() {
                    service.withdraw(&request("per_1"), word);
                    service.settle_ended(&ports, &NoFolders);
                }
                ports.heal();
                if is_next_run {
                    service = PermissionsService::resume(fence(1), &ports);
                } else {
                    service.handle(Command::FenceAdvanced(fence(2)), &ports, &clock).unwrap();
                }
                service.settle_ended(&ports, &NoFolders);
                let case = format!("ran: {has_run}, said: {word:?}, next run: {is_next_run}, stuck: {is_stuck}");
                let left = (ports.remembers(&project()), ports.journal.lock().unwrap().len());
                assert_eq!(left, (word.unwrap_or(has_run), 0), "{case}");
                assert_eq!(service.snapshot(), &Snapshot::default(), "{case}");
            }
        }
    }
}

/// The deadline passed after a rule was saved and could not be taken back: the card goes once it is.
#[test]
fn a_card_whose_rule_still_stands_goes_only_when_that_is_taken_back() {
    let (ports, clock) = (Recorder::with(Fault::PersistAmbiguousAndStuck), clock());
    let mut service = shown(&ports, &clock);
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Err(DomainError::SaveFailed));
    service.withdraw(&request("per_1"), None);
    assert!(!service.settle_ended(&ports, &NoFolders));
    assert!(service.snapshot().pending.contains_key(&request("per_1")), "the card still says so");
    // Any press on it does that and nothing else: the engine is not told of a request that is over.
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_2"), Err(DomainError::ReplyRefused));
    ports.heal();
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_3"), Err(DomainError::UnknownRequest));
    assert_eq!((service.snapshot(), ports.remembers(&project())), (&Snapshot::default(), false));
    assert!(!engine_calls(&ports).iter().any(|call| call.starts_with("once:")), "{:?}", ports.calls());
}

/// What may have reached the engine is only ever sent again, under the id it had, also after a restart. What failed here
/// before the engine was told holds no other answer up: the user could not even refuse then.
#[test]
fn only_the_same_answer_repeats_an_unsettled_decision_and_no_other_is_taken_until_it_settled() {
    const PENDING: Result<Option<DecisionId>, DomainError> = Err(DomainError::DecisionPendingReconciliation);
    let answers = [Some(ApprovalScope::Once), Some(project()), None];
    let repeats = |service: &PermissionsService, answer: &Option<ApprovalScope>| {
        service.repeats(&request("per_1"), answer.as_ref())
    };
    let same = || Ok(Some(decision("dec_0")));
    let clock = clock();

    // An earlier run recorded one, or none did, and the engine asks it again. What was to stand for good is taken back in
    // any case, so that it can be answered anew.
    for made in &answers {
        let ports = Recorder::default();
        let earlier =
            Decision { id: decision("dec_0"), allows: made.clone(), fingerprint: fingerprint(1), fence: fence(1) };
        let left = UnconfirmedDecision::new(earlier, PolicyWriteDelta::default());
        *ports.journal.lock().unwrap() = [(request("per_1"), left)].into();
        let mut service = PermissionsService::resume(fence(1), &ports);
        let asked = Command::Asked {
            request: request("per_1"),
            fingerprint: fingerprint(1),
            fence: fence(1),
            kind: RequestKind::Generic,
        };
        service.handle(asked, &ports, &clock).unwrap();
        for answer in &answers {
            let expected = match made {
                _ if answer == made => same(),
                Some(allowed) if is_persistent(allowed) => Ok(None),
                // The decision itself says so, below.
                Some(_) if answer.is_some() => same(),
                _ => PENDING,
            };
            assert_eq!(repeats(&service, answer), expected, "{made:?}, then {answer:?}");
        }
        assert_eq!(repeats(&shown(&ports, &clock), made), Ok(None), "{made:?} is a decision of its own");
        match made {
            Some(allowed) if is_persistent(allowed) => {
                decide(&mut service, &ports, &clock, ApprovalScope::Once, "dec_1").unwrap();
            }
            Some(_) => {
                let wider = decide(&mut service, &ports, &clock, project(), "dec_0");
                assert_eq!(wider, Err(DomainError::DecisionPendingReconciliation));
            }
            None => {}
        }
    }

    // The rule was saved and could not be taken back before the engine was told.
    let ports = Recorder::with(Fault::PersistAmbiguousAndStuck);
    let mut service = shown(&ports, &clock);
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_0"), Err(DomainError::SaveFailed));
    for (answer, expected) in answers.iter().zip([Ok(None), same(), Ok(None)]) {
        assert_eq!(repeats(&service, answer), expected, "{answer:?}");
    }

    // The engine may have it. What the user presses now is told so by the decision itself, a refusal at once.
    let ports = Recorder::with(Fault::ReplyAmbiguous);
    let mut service = shown(&ports, &clock);
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_0"), Err(DomainError::ReplyUnconfirmed));
    for (answer, expected) in answers.iter().zip([same(), same(), PENDING]) {
        assert_eq!(repeats(&service, answer), expected, "{answer:?}");
    }
    let once = decide(&mut service, &ports, &clock, ApprovalScope::Once, "dec_0");
    assert_eq!(once, Err(DomainError::DecisionPendingReconciliation));
}

#[test]
fn a_withdrawn_request_can_no_longer_be_decided_and_nothing_is_replied() {
    let (ports, clock) = (Recorder::default(), clock());
    let mut service = shown(&ports, &clock);
    service.withdraw(&request("per_1"), None);
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Err(DomainError::UnknownRequest));
    assert_eq!(service.handle(refusal(), &ports, &clock), Err(DomainError::UnknownRequest));
    assert!(ports.calls().is_empty(), "neither a rule nor a reply: {:?}", ports.calls());
}

#[test]
fn a_new_identity_clears_awaiting_decisions() {
    let (ports, clock) = (Recorder::with(Fault::ReplyAmbiguous), clock());
    let mut service = shown(&ports, &clock);
    assert_eq!(decide(&mut service, &ports, &clock, ApprovalScope::Once, "dec_1"), Err(DomainError::ReplyUnconfirmed));
    service.handle(Command::FenceAdvanced(fence(2)), &ports, &clock).unwrap();
    assert!(service.snapshot().changes.is_empty());
    assert_eq!(ports.calls().last().map(String::as_str), Some("cleared:per_1"));
}

#[test]
fn conflicting_windows_take_only_the_first_decision_and_a_decision_never_crosses_requests() {
    // Window 1 approves, window 2 rejects: only the first takes effect.
    let (ports, clock) = (Recorder::default(), clock());
    let mut service = shown(&ports, &clock);
    let receipt = decide(&mut service, &ports, &clock, ApprovalScope::Once, "dec_w1").unwrap().unwrap();
    assert_eq!(service.handle(refusal(), &ports, &clock), Err(DomainError::UnknownRequest));
    assert_eq!(decide(&mut service, &ports, &clock, ApprovalScope::Once, "dec_w2"), Err(DomainError::UnknownRequest));
    assert_eq!(decide(&mut service, &ports, &clock, ApprovalScope::Once, "dec_w1"), Ok(Some(receipt.clone())));
    assert_eq!(engine_calls(&ports), ["once:per_1"], "one reply for the request");

    // The reverse order: the rejection wins and the late approval is refused.
    let (ports_b, clock_b) = (Recorder::default(), self::clock());
    let mut other = shown(&ports_b, &clock_b);
    other.handle(refusal(), &ports_b, &clock_b).unwrap();
    assert_eq!(decide(&mut other, &ports_b, &clock_b, ApprovalScope::Once, "dec_w1"), Err(DomainError::UnknownRequest));
    assert_eq!(engine_calls(&ports_b), ["reject:per_1"]);

    // An older decision id replayed on a new request approves nothing.
    let asked = Command::Asked {
        request: request("per_2"),
        fingerprint: fingerprint(1),
        fence: fence(1),
        kind: RequestKind::Generic,
    };
    service.handle(asked, &ports, &clock).unwrap();
    let replayed = Command::Decide {
        request: request("per_2"),
        decision: decision("dec_w1"),
        fingerprint: fingerprint(1),
        scope: ApprovalScope::Once,
        fence: fence(1),
    };
    assert_eq!(service.handle(replayed, &ports, &clock), Err(DomainError::DecisionReused));
    assert_eq!(engine_calls(&ports), ["once:per_1"], "no reply for the new request");
    assert!(service.snapshot().pending.contains_key(&request("per_2")));
    assert_eq!(service.snapshot().receipts, [receipt]);
    // A fresh decision for the new request still works.
    let fresh = Command::Decide {
        request: request("per_2"),
        decision: decision("dec_w3"),
        fingerprint: fingerprint(1),
        scope: ApprovalScope::Once,
        fence: fence(1),
    };
    assert_eq!(service.handle(fresh, &ports, &clock).unwrap().unwrap().request_id, request("per_2"));

    // A decision awaiting reconciliation cannot be reused for another request either.
    let (ports_c, clock_c) = (Recorder::with(Fault::ReplyAmbiguous), self::clock());
    let mut pending = shown(&ports_c, &clock_c);
    assert_eq!(
        decide(&mut pending, &ports_c, &clock_c, ApprovalScope::Once, "dec_a"),
        Err(DomainError::ReplyUnconfirmed)
    );
    let asked = Command::Asked {
        request: request("per_2"),
        fingerprint: fingerprint(1),
        fence: fence(1),
        kind: RequestKind::Generic,
    };
    pending.handle(asked, &ports_c, &clock_c).unwrap();
    let crossing = Command::Decide {
        request: request("per_2"),
        decision: decision("dec_a"),
        fingerprint: fingerprint(1),
        scope: ApprovalScope::Once,
        fence: fence(1),
    };
    assert_eq!(pending.handle(crossing, &ports_c, &clock_c), Err(DomainError::DecisionReused));
}

/// Item 11: a rejection must be on record before calling `reply_reject`,
/// clear on confirmed/definite outcome, and abort before calling `reply_reject` if the journal write fails.
#[test]
fn reject_records_decision_state_before_calling_reply_reject_and_blocks_on_journal_failure() {
    let reject = refusal;

    let (ports, clock) = (Recorder::default(), self::clock());
    let mut service = shown(&ports, &clock);
    service.handle(reject(), &ports, &clock).unwrap();
    assert_eq!(ports.calls(), ["rejecting:per_1", "reject:per_1", "cleared:per_1"]);

    let (ports, clock) = (Recorder::with(Fault::RejectAmbiguous), self::clock());
    let mut service = shown(&ports, &clock);
    assert_eq!(service.handle(reject(), &ports, &clock), Err(DomainError::ReplyUnconfirmed));
    assert_eq!(ports.calls(), ["rejecting:per_1", "reject:per_1"]);

    let (ports, clock) = (Recorder::with(Fault::RecordFailed), self::clock());
    let mut service = shown(&ports, &clock);
    assert_eq!(service.handle(reject(), &ports, &clock), Err(DomainError::SaveFailed));
    assert_eq!(ports.calls(), ["rejecting:per_1"], "journal failure must stop before reply_reject");
    assert!(service.snapshot().pending.contains_key(&request("per_1")));
}
