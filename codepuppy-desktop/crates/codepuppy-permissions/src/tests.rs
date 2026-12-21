//! R4: a persistent approval is saved before the single `once` reply; a failed save never
//! releases the engine; replays of one decision call no port twice; fences and fingerprints
//! are checked before any side effect.

use std::sync::Mutex;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration, ProjectId};
use codepuppy_contracts::ports::ManualClock;
use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest, UtcTimestamp};

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Fault {
    #[default]
    None,
    PersistDefinite,
    PersistAmbiguous,
    ReplyAmbiguous,
}

/// Records every port call in order.
#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<String>>,
    fault: Mutex<Fault>,
}

impl Recorder {
    fn with(fault: Fault) -> Self {
        Self { fault: Mutex::new(fault), ..Self::default() }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn heal(&self) {
        *self.fault.lock().unwrap() = Fault::None;
    }
}

impl Ports for Recorder {
    fn persist_policy(
        &self,
        scope: &ApprovalScope,
        _fingerprint: &PermissionFingerprint,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        self.calls.lock().unwrap().push(format!("persist:{scope:?}"));
        match *self.fault.lock().unwrap() {
            Fault::PersistDefinite => Err(MutationFailure::definite(StorageFailure::StorageFull)),
            Fault::PersistAmbiguous => Err(MutationFailure::Ambiguous {
                correlation_id: String::from("policy"),
                cause: AmbiguousCause::DurabilityUnconfirmed,
            }),
            _ => Ok(()),
        }
    }

    fn reply_once(&self, request: &ApprovalRequestId, _fence: &EpochFence) -> Result<(), MutationFailure<DomainError>> {
        self.calls.lock().unwrap().push(format!("once:{}", request.as_str()));
        match *self.fault.lock().unwrap() {
            Fault::ReplyAmbiguous => Err(MutationFailure::Ambiguous {
                correlation_id: String::from("reply"),
                cause: AmbiguousCause::Timeout,
            }),
            _ => Ok(()),
        }
    }

    fn reply_reject(
        &self,
        request: &ApprovalRequestId,
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<DomainError>> {
        self.calls.lock().unwrap().push(format!("reject:{}", request.as_str()));
        Ok(())
    }
}

fn fence(epoch: u64) -> EpochFence {
    EpochFence {
        account_epoch: AccountEpoch::new(epoch),
        engine_generation: EngineGeneration::new(2),
        workspace_id: None,
    }
}

fn request(id: &str) -> ApprovalRequestId {
    ApprovalRequestId::new(id).unwrap()
}

fn decision(id: &str) -> DecisionId {
    DecisionId::new(id).unwrap()
}

fn fingerprint(byte: u8) -> PermissionFingerprint {
    PermissionFingerprint::new(Sha256Digest::from_bytes([byte; 32]))
}

fn project() -> ApprovalScope {
    ApprovalScope::Project { project_id: ProjectId::new("prj_1").unwrap(), workspace_key: String::from("ws") }
}

fn clock() -> ManualClock {
    ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_700_000_000_000))
}

/// A service with request `per_1` shown at fingerprint `1`.
fn shown(ports: &Recorder, clock: &ManualClock) -> PermissionsService {
    let mut service = PermissionsService::new(fence(1));
    service
        .handle(
            Command::Asked { request: request("per_1"), fingerprint: fingerprint(1), fence: fence(1) },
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

#[test]
fn persistent_scopes_persist_first_then_reply_once_exactly_once() {
    for scope in [project(), ApprovalScope::User] {
        let (ports, clock) = (Recorder::default(), clock());
        let mut service = shown(&ports, &clock);
        let receipt = decide(&mut service, &ports, &clock, scope.clone(), "dec_1").unwrap().unwrap();
        assert_eq!(ports.calls(), [format!("persist:{scope:?}"), String::from("once:per_1")]);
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
        assert_eq!(ports.calls(), ["once:per_1"]);
    }
}

#[test]
fn a_failed_save_never_releases_the_engine_and_a_retry_saves_again_first() {
    for fault in [Fault::PersistDefinite, Fault::PersistAmbiguous] {
        let (ports, clock) = (Recorder::with(fault), clock());
        let mut service = shown(&ports, &clock);
        assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_1"), Err(DomainError::SaveFailed));
        assert_eq!(ports.calls(), [format!("persist:{:?}", project())], "{fault:?}: no reply after a failed save");
        assert!(service.snapshot().receipts.is_empty());
        assert!(service.snapshot().pending.contains_key(&request("per_1")), "the request stays decidable");
        ports.heal();
        decide(&mut service, &ports, &clock, project(), "dec_1").unwrap();
        assert_eq!(
            ports.calls(),
            [format!("persist:{:?}", project()), format!("persist:{:?}", project()), String::from("once:per_1")]
        );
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
    assert_eq!(ports.calls().len(), 2, "persist and once ran exactly once");
    // A different decision for the already-answered request is unknown, not a second reply.
    assert_eq!(decide(&mut service, &ports, &clock, project(), "dec_2"), Err(DomainError::UnknownRequest));
    assert_eq!(ports.calls().len(), 2);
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
    assert!(ports.calls().is_empty());
    // A new account epoch drops what was shown under the old one.
    service.handle(Command::FenceAdvanced(fence(2)), &ports, &clock).unwrap();
    assert!(service.snapshot().pending.is_empty());
    assert_eq!(decide(&mut service, &ports, &clock, ApprovalScope::Once, "dec_1"), Err(DomainError::StaleFence));
    assert!(ports.calls().is_empty());
}

#[test]
fn an_unconfirmed_reply_records_no_receipt_and_the_request_stays_answerable() {
    let (ports, clock) = (Recorder::with(Fault::ReplyAmbiguous), clock());
    let mut service = shown(&ports, &clock);
    assert_eq!(decide(&mut service, &ports, &clock, ApprovalScope::Once, "dec_1"), Err(DomainError::ReplyUnconfirmed));
    assert!(service.snapshot().receipts.is_empty());
    let reject = Command::Reject { request: request("per_1"), fence: fence(1) };
    assert_eq!(service.handle(reject.clone(), &ports, &clock), Ok(None));
    assert_eq!(ports.calls(), ["once:per_1", "reject:per_1"]);
    assert_eq!(service.handle(reject, &ports, &clock), Err(DomainError::UnknownRequest));
}
