//! AC-13: a billable cloud call is ledgered before it is sent, an ambiguous answer is resolved
//! read-only by request id with zero duplicate sends, and a run never crosses an account change.

use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use codepuppy_contracts::storage::StorageFailure;

use super::{Harness, epoch, job};
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService, DispatchOutcome, PendingState, ReconcileFinding};
use crate::limits::CheckedLimits;
use crate::tools::{CloudRequestPlanner, CloudToolCall, FirstPartyCloudTool, IdempotencyKey, UploadConsentLedger};
use crate::{Command, DomainError};

fn dispatch_call() -> CloudToolCall {
    CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec())
}

fn ambiguous(cause: AmbiguousCause) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
    Err(MutationFailure::Ambiguous { correlation_id: String::from("req"), cause })
}

struct Fixture {
    limits: CheckedLimits,
    consents: UploadConsentLedger,
}

impl Fixture {
    fn new() -> Self {
        Self { limits: CheckedLimits::locked().unwrap(), consents: UploadConsentLedger::new() }
    }

    fn planner(&self) -> CloudRequestPlanner<'_> {
        CloudRequestPlanner::new(&self.limits, &self.consents)
    }
}

#[test]
fn an_ambiguous_billable_dispatch_is_reconciled_by_request_id_without_a_second_post() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(ambiguous(AmbiguousCause::Timeout));
    h.transport.find(ReconcileFinding::Received { job: Some(job("job_7")) });

    let outcome = service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();

    let sent = h.transport.sent(0);
    assert_eq!(h.transport.send_count(), 1, "the timed-out POST is never repeated");
    assert_eq!(*h.transport.lookups.lock().unwrap(), vec![(epoch(1), sent.request_id().clone())]);
    assert_eq!(outcome, DispatchOutcome::Accepted { request_id: sent.request_id().clone(), job: job("job_7") });
    let run = service.run(sent.request_id()).unwrap();
    assert!(matches!(&run.state, PendingState::Accepted { job: accepted, .. } if accepted == &job("job_7")));
    assert_eq!(service.pollable(epoch(1)).len(), 1);
}

#[test]
fn the_run_is_on_disk_before_the_request_leaves() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_1") }));
    service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    let at_send = h.transport.ledger_at_send.lock().unwrap()[0].clone().unwrap();
    let text = String::from_utf8(at_send).unwrap();
    assert!(text.contains("\"pre-committed\""), "{text}");
    assert!(text.contains(h.transport.sent(0).request_id().as_str()));
    assert!(h.storage.text(CloudStateFile::PendingRuns).contains("\"accepted\""));
}

#[test]
fn a_ledger_that_cannot_be_written_sends_nothing() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.storage.fail_next_write(MutationFailure::definite(StorageFailure::StorageFull));
    let outcome = service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx());
    assert_eq!(outcome, Err(DomainError::Storage(StorageFailure::StorageFull)));
    assert_eq!(h.transport.send_count(), 0);
    assert!(service.runs().is_empty());
    h.storage.fail_next_write(MutationFailure::Ambiguous {
        correlation_id: String::from("w"),
        cause: AmbiguousCause::DurabilityUnconfirmed,
    });
    assert_eq!(service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()), Err(DomainError::StorageUnconfirmed));
    assert_eq!(h.transport.send_count(), 0);
}

#[test]
fn an_unreachable_lookup_keeps_the_run_and_a_later_lookup_settles_it_without_resending() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(ambiguous(AmbiguousCause::Transport));
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport });
    let first = service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    let request_id = h.transport.sent(0).request_id().clone();
    assert_eq!(
        first,
        DispatchOutcome::Unconfirmed { request_id: request_id.clone(), cause: AmbiguousCause::Transport }
    );
    assert!(service.pollable(epoch(1)).is_empty(), "an unconfirmed run is not polled");

    h.transport.find(ReconcileFinding::Received { job: Some(job("job_2")) });
    let second = service.reconcile(&request_id, &h.ctx()).unwrap();
    assert_eq!(second, DispatchOutcome::Accepted { request_id: request_id.clone(), job: job("job_2") });
    assert_eq!(h.transport.send_count(), 1);
    assert_eq!(h.transport.lookup_count(), 2);
    assert_eq!(service.reconcile(&request_id, &h.ctx()), Err(DomainError::InvalidState));
}

#[test]
fn a_request_the_cloud_never_received_is_resent_only_on_request_with_the_same_key() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(ambiguous(AmbiguousCause::ServerError));
    h.transport.find(ReconcileFinding::NotReceived);
    let call = dispatch_call();
    let outcome = service.dispatch(&call, &fixture.planner(), &h.ctx()).unwrap();
    let first = h.transport.sent(0);
    assert_eq!(outcome, DispatchOutcome::NotReceived { request_id: first.request_id().clone() });
    assert_eq!(h.transport.send_count(), 1, "not received is reported, never auto-resent");

    let mut edited = call.clone();
    edited.body = br#"{"kind":"something-else"}"#.to_vec();
    assert_eq!(
        service.resend_not_received(first.request_id(), &edited, &fixture.planner(), &h.ctx()),
        Err(DomainError::InvalidCall),
        "a resend must be the same intent"
    );

    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_3") }));
    let resent = service.resend_not_received(first.request_id(), &call, &fixture.planner(), &h.ctx()).unwrap();
    let second = h.transport.sent(1);
    assert_eq!(second.request_id(), first.request_id());
    assert_eq!(second.idempotency_key(), first.idempotency_key());
    assert_eq!(second.idempotency_key(), Some(&IdempotencyKey::for_request(first.request_id())));
    assert_eq!(resent, DispatchOutcome::Accepted { request_id: first.request_id().clone(), job: job("job_3") });
    assert_eq!(
        service.resend_not_received(first.request_id(), &call, &fixture.planner(), &h.ctx()),
        Err(DomainError::InvalidState)
    );
}

#[test]
fn an_account_change_in_flight_never_attaches_the_old_job_to_the_new_account() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.switch_account_during_next_send();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_old") }));

    let outcome = service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    let request_id = h.transport.sent(0).request_id().clone();

    assert_eq!(outcome, DispatchOutcome::DiscardedStaleEpoch { request_id: request_id.clone() });
    assert_eq!(service.run(&request_id).unwrap().state, PendingState::Frozen { job: Some(job("job_old")) });
    assert!(service.pollable(epoch(2)).is_empty(), "the old job is never polled under the new account");
    assert!(service.pollable(epoch(1)).is_empty());
    assert_eq!(service.authorize_artifacts(&job("job_old"), &h.ctx()), Err(DomainError::StaleEpoch));
    assert_eq!(service.settle_job(&job("job_old"), &h.ctx()), Err(DomainError::StaleEpoch));
    assert_eq!(service.reconcile(&request_id, &h.ctx()), Err(DomainError::StaleEpoch));
    assert_eq!(
        service.resend_not_received(&request_id, &dispatch_call(), &fixture.planner(), &h.ctx()),
        Err(DomainError::StaleEpoch)
    );
    assert_eq!(h.transport.send_count(), 1);
    assert_eq!(h.transport.lookup_count(), 0);
}

#[test]
fn an_account_change_during_the_lookup_freezes_the_run() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(ambiguous(AmbiguousCause::Timeout));
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    let request_id = h.transport.sent(0).request_id().clone();

    h.account.switch_to(2);
    service.apply(Command::AccountChanged(epoch(2)), &h.ctx()).unwrap();
    assert!(service.run(&request_id).unwrap().is_frozen());
    assert_eq!(service.reconcile(&request_id, &h.ctx()), Err(DomainError::StaleEpoch));
    assert_eq!(h.transport.lookup_count(), 1, "a frozen run is never looked up again");
    service.apply(Command::DiscardFrozen, &h.ctx()).unwrap();
    assert!(service.runs().is_empty());
}

#[test]
fn startup_recovery_looks_up_unknown_runs_read_only_and_freezes_other_accounts() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut before_crash = CloudJobService::load(h.storage.as_ref()).unwrap();
    // The first call crashes between the ledger write and the answer: simulate by an
    // unreachable lookup, then a second call under the same account.
    h.transport.answer(ambiguous(AmbiguousCause::Transport));
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport });
    before_crash.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    let kept = h.transport.sent(0).request_id().clone();

    let mut restarted = CloudJobService::load(h.storage.as_ref()).unwrap();
    assert_eq!(restarted.runs(), before_crash.runs(), "the ledger survives a restart");
    h.transport.find(ReconcileFinding::Received { job: Some(job("job_9")) });
    let report = restarted.recover_on_startup(&h.ctx());
    assert_eq!(report.frozen, 0);
    assert_eq!(report.reconciled, vec![DispatchOutcome::Accepted { request_id: kept.clone(), job: job("job_9") }]);
    assert_eq!(h.transport.send_count(), 1, "recovery never resends");

    h.account.switch_to(3);
    let mut next_account = CloudJobService::load(h.storage.as_ref()).unwrap();
    let report = next_account.recover_on_startup(&h.ctx());
    assert_eq!(report.frozen, 1);
    assert!(report.reconciled.is_empty(), "another account's runs are not looked up");
    assert_eq!(next_account.run(&kept).unwrap().state, PendingState::Frozen { job: Some(job("job_9")) });
    assert_eq!(h.transport.lookup_count(), 2);
}

#[test]
fn definite_refusals_and_synchronous_answers_leave_the_ledger() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Err(MutationFailure::definite(CloudFailure::PaymentRequired)));
    let refused = service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    assert!(matches!(refused, DispatchOutcome::Refused { failure: CloudFailure::PaymentRequired, .. }));
    assert!(service.runs().is_empty());

    h.transport.answer(Ok(CloudAnswer::Body(br#"{"results":[]}"#.to_vec())));
    let search = CloudToolCall::new(FirstPartyCloudTool::WebSearch, br#"{"query":"rust"}"#.to_vec());
    let answered = service.dispatch(&search, &fixture.planner(), &h.ctx()).unwrap();
    assert!(matches!(answered, DispatchOutcome::Answered { ref body, .. } if body == br#"{"results":[]}"#));
    assert!(service.runs().is_empty());

    h.transport.answer(ambiguous(AmbiguousCause::Timeout));
    h.transport.find(ReconcileFinding::Received { job: None });
    let lost = service.dispatch(&search, &fixture.planner(), &h.ctx()).unwrap();
    assert!(matches!(lost, DispatchOutcome::ReceivedWithoutResult { .. }));
    assert!(service.runs().is_empty());
    assert_eq!(h.transport.send_count(), 3);
}

#[test]
fn free_reads_are_not_ledgered_or_looked_up() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(ambiguous(AmbiguousCause::Timeout));
    let mut status = CloudToolCall::new(FirstPartyCloudTool::Status, Vec::new());
    status.job = Some(job("job_1"));
    let outcome = service.dispatch(&status, &fixture.planner(), &h.ctx()).unwrap();
    assert!(matches!(outcome, DispatchOutcome::Unconfirmed { cause: AmbiguousCause::Timeout, .. }));
    assert_eq!(h.transport.lookup_count(), 0);
    assert!(service.runs().is_empty());
    assert_eq!(h.storage.get(CloudStateFile::PendingRuns), None);
}

#[test]
fn settling_an_accepted_job_removes_it_and_an_unreadable_ledger_is_left_untouched() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_5") }));
    service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    assert!(service.authorize_artifacts(&job("job_5"), &h.ctx()).is_ok());
    let settled = service.apply(Command::JobSettled { job: job("job_5") }, &h.ctx()).unwrap();
    assert!(settled.pending.is_empty());
    assert_eq!(service.authorize_artifacts(&job("job_5"), &h.ctx()), Err(DomainError::UnknownJob));

    h.storage.put(CloudStateFile::PendingRuns, b"{not json");
    assert_eq!(CloudJobService::load(h.storage.as_ref()), Err(DomainError::CorruptState));
    assert_eq!(h.storage.get(CloudStateFile::PendingRuns).unwrap(), b"{not json");
}

#[test]
fn a_save_that_fails_after_the_answer_keeps_the_outcome_and_marks_the_ledger_unsaved() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let mut service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_6") }));
    // The pre-commit write succeeds; the write after the answer fails.
    let call = dispatch_call();
    let storage = h.storage.clone();
    let planner = fixture.planner();
    let ctx = h.ctx();
    let before = storage.writes.load(std::sync::atomic::Ordering::SeqCst);
    // Arrange the failure for the second write of this dispatch.
    struct FailSecond<'a>(&'a super::MemoryStorage, std::sync::atomic::AtomicU64);
    impl crate::CloudStoragePorts for FailSecond<'_> {
        fn read(&self, file: CloudStateFile) -> Result<codepuppy_contracts::storage::RawReadOutcome, StorageFailure> {
            self.0.read(file)
        }
        fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            if self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                return Err(MutationFailure::definite(StorageFailure::Interrupted));
            }
            self.0.write(file, bytes)
        }
    }
    let failing = FailSecond(storage.as_ref(), std::sync::atomic::AtomicU64::new(0));
    let ctx = crate::jobs::CloudContext { storage: &failing, ..ctx };
    let outcome = service.dispatch(&call, &planner, &ctx).unwrap();
    assert!(matches!(outcome, DispatchOutcome::Accepted { .. }));
    assert!(service.snapshot().unsaved);
    assert_eq!(storage.writes.load(std::sync::atomic::Ordering::SeqCst), before + 1);
    service.flush(storage.as_ref()).unwrap();
    assert!(!service.snapshot().unsaved);
    assert!(storage.text(CloudStateFile::PendingRuns).contains("job_6"));
}
