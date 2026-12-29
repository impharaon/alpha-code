//! AC-13: a billable cloud call is ledgered before it is sent, an ambiguous answer is resolved
//! read-only by request id with zero duplicate sends, and a run never crosses an account change.

use codepuppy_contracts::entities::{CanonicalDirectory, SessionId};
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use codepuppy_contracts::storage::StorageFailure;

use super::{Harness, account, epoch, job};
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService, DispatchOutcome, PendingState, ReconcileFinding};
use crate::limits::CheckedLimits;
use crate::tasks::TaskOrder;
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
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(ambiguous(AmbiguousCause::Timeout));
    h.transport.find(ReconcileFinding::Received { job: Some(job("job_7")) });

    let outcome = service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();

    let sent = h.transport.sent(0);
    assert_eq!(h.transport.send_count(), 1, "the timed-out POST is never repeated");
    assert_eq!(*h.transport.lookups.lock().unwrap(), vec![(epoch(1), sent.request_id().clone())]);
    assert_eq!(outcome, DispatchOutcome::Accepted { request_id: sent.request_id().clone(), job: job("job_7") });
    let run = service.run(sent.request_id()).unwrap();
    assert!(matches!(&run.state, PendingState::Accepted { job: accepted, .. } if accepted == &job("job_7")));
    assert_eq!(service.pollable(&account(1)).len(), 1);
}

#[test]
fn the_run_is_on_disk_before_the_request_leaves() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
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
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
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
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(ambiguous(AmbiguousCause::Transport));
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport });
    let first = service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    let request_id = h.transport.sent(0).request_id().clone();
    assert_eq!(
        first,
        DispatchOutcome::Unconfirmed { request_id: request_id.clone(), cause: AmbiguousCause::Transport }
    );
    assert!(service.pollable(&account(1)).is_empty(), "an unconfirmed run is not polled");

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
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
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
        service.send_again(first.request_id(), &edited, &fixture.planner(), &h.ctx()),
        Err(DomainError::InvalidCall),
        "a resend must be the same intent"
    );

    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_3") }));
    let resent = service.send_again(first.request_id(), &call, &fixture.planner(), &h.ctx()).unwrap();
    let second = h.transport.sent(1);
    assert_eq!(second.request_id(), first.request_id());
    assert_eq!(second.idempotency_key(), first.idempotency_key());
    assert_eq!(second.idempotency_key(), Some(&IdempotencyKey::for_request(first.request_id())));
    assert_eq!(resent, DispatchOutcome::Accepted { request_id: first.request_id().clone(), job: job("job_3") });
    assert_eq!(
        service.send_again(first.request_id(), &call, &fixture.planner(), &h.ctx()),
        Err(DomainError::InvalidState)
    );
}

/// Nobody can say whether the task is there, and the tool call that wants it comes again: its task keeps its key
/// until the cloud has answered for it, so that it is started once.
#[test]
fn a_task_nobody_knows_about_is_asked_for_under_its_key_until_the_cloud_answers_for_it() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let ask = |service: &CloudJobService, call: &CloudToolCall| service.dispatch(call, &fixture.planner(), &h.ctx());
    let mine = CloudToolCall {
        caller: Some(crate::caller_of("/work", "ses_1", "build", "call_1", "msg_1")),
        ..dispatch_call()
    };
    let lost = || {
        h.transport.answer(ambiguous(AmbiguousCause::Timeout));
        h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    };
    lost();
    ask(&service, &mine).unwrap();
    let first = h.transport.sent(0);

    // Also after a restart, and a refusal to talk says nothing about the task that may be there.
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    for failure in [CloudFailure::Unauthorized, CloudFailure::Forbidden, CloudFailure::RateLimited] {
        h.transport.answer(Err(MutationFailure::definite(failure.clone())));
        let request_id = first.request_id().clone();
        assert_eq!(ask(&service, &mine), Ok(DispatchOutcome::Refused { request_id, failure, prior_unconfirmed: true }));
        assert!(matches!(service.runs()[0].state, PendingState::Unconfirmed { .. }), "{:?}", service.runs());
    }

    // Another task is another one, and so is an equal one of a form or of another chat.
    let mut other = dispatch_call();
    other.body = br#"{"kind":"doc-gen"}"#.to_vec();
    let mut chat = dispatch_call();
    let folder = CanonicalDirectory::new("/work/notes").unwrap();
    chat.order = Some(TaskOrder { kind: None, folder, session: Some(SessionId::new("ses_1").unwrap()), run: None });
    for call in [&other, &dispatch_call(), &chat] {
        lost();
        ask(&service, call).unwrap();
    }
    assert_eq!(service.runs().len(), 4);

    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_7") }));
    let request_id = first.request_id().clone();
    assert_eq!(ask(&service, &mine), Ok(DispatchOutcome::Accepted { request_id, job: job("job_7") }));
    let keys: Vec<_> =
        (0..h.transport.send_count()).map(|at| h.transport.sent(at).idempotency_key().cloned()).collect();
    let is_first = |key: &&Option<IdempotencyKey>| **key == first.idempotency_key().cloned();
    assert_eq!((keys.len(), keys.iter().filter(is_first).count()), (8, 5));

    // It is known now. Whoever asks for it once more wants another one.
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_8") }));
    ask(&service, &mine).unwrap();
    assert_eq!(service.runs().len(), 5);
}

#[test]
fn an_account_change_in_flight_never_attaches_the_old_job_to_the_new_account() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.switch_account_during_next_send();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_old") }));

    let outcome = service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    let request_id = h.transport.sent(0).request_id().clone();

    assert_eq!(outcome, DispatchOutcome::DiscardedStaleEpoch { request_id: request_id.clone() });
    assert_eq!(service.run(&request_id).unwrap().job(), Some(&job("job_old")), "it says what the account started");
    assert!(service.pollable(&account(2)).is_empty(), "the old job is never polled under the new account");
    assert_eq!(service.authorize_artifacts(&job("job_old"), &h.ctx()), Err(DomainError::StaleEpoch));
    assert_eq!(service.settle_job(&job("job_old"), &h.ctx()), Err(DomainError::StaleEpoch));
    assert_eq!(service.reconcile(&request_id, &h.ctx()), Err(DomainError::StaleEpoch));
    assert_eq!(
        service.send_again(&request_id, &dispatch_call(), &fixture.planner(), &h.ctx()),
        Err(DomainError::StaleEpoch)
    );
    assert_eq!(h.transport.send_count(), 1);
    assert_eq!(h.transport.lookup_count(), 0);

    // Its own account goes on with it.
    h.account.becomes(3, Some(account(1)));
    assert_eq!(service.pollable(&account(1)).len(), 1);
    assert_eq!(service.settle_job(&job("job_old"), &h.ctx()).unwrap().request_id, request_id);
}

/// The number of a sign-in begins anew with the application, so another account may have the one a run began under.
#[test]
fn a_run_waits_for_its_own_account_whatever_the_number_of_the_sign_in() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(ambiguous(AmbiguousCause::Timeout));
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    let request_id = h.transport.sent(0).request_id().clone();

    for (number, id) in [(1, Some(account(2))), (2, Some(account(2))), (1, None)] {
        h.account.becomes(number, id);
        let service = CloudJobService::load(h.storage.as_ref()).unwrap();
        assert_eq!(service.recover_on_startup(&h.ctx()).reconciled, []);
        assert_eq!(service.reconcile(&request_id, &h.ctx()), Err(DomainError::StaleEpoch));
        // The same task is another one there, and nobody at all starts none.
        h.transport.answer(Err(MutationFailure::definite(CloudFailure::RateLimited)));
        let refused = service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
        assert!(matches!(refused, DispatchOutcome::Refused { .. }), "{refused:?}");
    }
    assert_eq!((h.transport.lookup_count(), h.transport.send_count()), (1, 3));
    h.account.becomes(2, Some(account(1)));
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.find(ReconcileFinding::Received { job: Some(job("job_1")) });
    let report = service.recover_on_startup(&h.ctx());
    assert_eq!(report.reconciled, [DispatchOutcome::Accepted { request_id, job: job("job_1") }]);
}

#[test]
fn startup_recovery_looks_up_unknown_runs_read_only_and_leaves_those_of_other_accounts() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let before_crash = CloudJobService::load(h.storage.as_ref()).unwrap();
    // The first call crashes between the ledger write and the answer: simulate by an
    // unreachable lookup, then a second call under the same account.
    h.transport.answer(ambiguous(AmbiguousCause::Transport));
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport });
    before_crash.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    let kept = h.transport.sent(0).request_id().clone();

    let restarted = CloudJobService::load(h.storage.as_ref()).unwrap();
    assert_eq!(restarted.runs(), before_crash.runs(), "the ledger survives a restart");
    h.transport.find(ReconcileFinding::Received { job: Some(job("job_9")) });
    let report = restarted.recover_on_startup(&h.ctx());
    assert_eq!(report.reconciled, vec![DispatchOutcome::Accepted { request_id: kept.clone(), job: job("job_9") }]);
    assert_eq!(h.transport.send_count(), 1, "recovery never resends");

    h.account.switch_to(3);
    let next_account = CloudJobService::load(h.storage.as_ref()).unwrap();
    let report = next_account.recover_on_startup(&h.ctx());
    assert!(report.reconciled.is_empty(), "another account's runs are not looked up");
    assert_eq!(next_account.run(&kept).unwrap().job(), Some(&job("job_9")));
    assert_eq!(h.transport.lookup_count(), 2);
}

#[test]
fn definite_refusals_and_synchronous_answers_leave_the_ledger() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Err(MutationFailure::definite(CloudFailure::PaymentRequired { code: None })));
    let refused = service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    assert!(matches!(refused, DispatchOutcome::Refused { failure: CloudFailure::PaymentRequired { .. }, .. }));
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
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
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
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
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
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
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

/// A wish counts whether or not it can be written, and is written by the next one who can. One that comes while the
/// ledger is written is not in that, and is written after it.
#[test]
fn a_wish_that_was_not_written_with_the_others_is_written_with_the_next_change() {
    struct WishesMeanwhile<'a>(&'a super::MemoryStorage, &'a CloudJobService);
    impl crate::CloudStoragePorts for WishesMeanwhile<'_> {
        fn read(&self, file: CloudStateFile) -> Result<codepuppy_contracts::storage::RawReadOutcome, StorageFailure> {
            self.0.read(file)
        }
        fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            self.1.want_stop(&job("job_2"), &account(1)).unwrap();
            self.0.write(file, bytes)
        }
    }
    let (h, fixture) = (Harness::new(1), Fixture::new());
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    for id in ["job_1", "job_2"] {
        h.transport.answer(Ok(CloudAnswer::Accepted { job: job(id) }));
        service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    }
    let on_record = || CloudJobService::load(h.storage.as_ref()).unwrap().unwanted(&account(1));

    service.want_stop(&job("job_1"), &account(1)).unwrap();
    h.storage.fail_next_write(MutationFailure::definite(StorageFailure::StorageFull));
    assert_eq!(service.flush(h.storage.as_ref()), Err(DomainError::Storage(StorageFailure::StorageFull)));
    assert_eq!((service.unwanted(&account(1)), on_record()), (vec![job("job_1")], Vec::new()));
    service.flush(&WishesMeanwhile(h.storage.as_ref(), &service)).unwrap();
    assert_eq!(on_record(), [job("job_1")]);
    service.flush(h.storage.as_ref()).unwrap();
    assert_eq!(on_record(), [job("job_1"), job("job_2")]);
}

#[test]
fn a_restarted_counter_never_reuses_a_ledgered_request_id_or_rebinds_its_job() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let before_restart = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_7") }));
    before_restart.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    let first = h.transport.sent(0).request_id().clone();

    // The process restarts and its identifier counter starts over, as SequentialIdMint does.
    let restarted_ids = codepuppy_contracts::ports::SequentialIdMint::default();
    let ctx = crate::jobs::CloudContext { ids: &restarted_ids, ..h.ctx() };
    let restarted = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_8") }));
    let outcome = restarted.dispatch(&dispatch_call(), &fixture.planner(), &ctx).unwrap();

    let second = h.transport.sent(1).request_id().clone();
    assert_ne!(second, first, "a new call never takes a ledgered request id");
    assert_eq!(outcome, DispatchOutcome::Accepted { request_id: second.clone(), job: job("job_8") });
    assert_eq!(restarted.run(&first).unwrap().job(), Some(&job("job_7")), "the first run keeps its job");
    assert_eq!(restarted.run(&second).unwrap().job(), Some(&job("job_8")));
    assert_eq!(restarted.runs().len(), 2);
    assert_eq!(h.transport.send_count(), 2);
}

/// An identifier source that returns one request id forever.
struct StuckIds;

impl codepuppy_contracts::ports::IdMintPort for StuckIds {
    fn mint_session_id(
        &self,
    ) -> Result<codepuppy_contracts::entities::SessionId, codepuppy_contracts::entities::IdError> {
        codepuppy_contracts::entities::SessionId::new("ses_stuck")
    }
    fn mint_message_id(
        &self,
    ) -> Result<codepuppy_contracts::entities::MessageId, codepuppy_contracts::entities::IdError> {
        codepuppy_contracts::entities::MessageId::new("msg_stuck")
    }
    fn mint_part_id(&self) -> Result<codepuppy_contracts::entities::PartId, codepuppy_contracts::entities::IdError> {
        codepuppy_contracts::entities::PartId::new("prt_stuck")
    }
    fn mint_request_id(
        &self,
    ) -> Result<codepuppy_contracts::entities::RequestId, codepuppy_contracts::entities::IdError> {
        codepuppy_contracts::entities::RequestId::new("req_stuck")
    }
    fn mint_window_id(&self) -> codepuppy_contracts::entities::WindowId {
        codepuppy_contracts::entities::WindowId::new(1)
    }
    fn mint_lease_id(&self) -> codepuppy_contracts::primitives::LeaseId {
        codepuppy_contracts::primitives::LeaseId::new(1)
    }
}

#[test]
fn a_source_that_only_repeats_a_ledgered_request_id_is_refused_before_anything_is_sent() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let ctx = crate::jobs::CloudContext { ids: &StuckIds, ..h.ctx() };
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_7") }));
    service.dispatch(&dispatch_call(), &fixture.planner(), &ctx).unwrap();
    let ledger = h.storage.get(CloudStateFile::PendingRuns);
    let stuck = codepuppy_contracts::entities::RequestId::new("req_stuck").unwrap();

    assert_eq!(
        service.dispatch(&dispatch_call(), &fixture.planner(), &ctx),
        Err(DomainError::DuplicateRequestId(stuck.clone()))
    );
    let mut status = CloudToolCall::new(FirstPartyCloudTool::Status, Vec::new());
    status.job = Some(job("job_7"));
    assert_eq!(
        service.dispatch(&status, &fixture.planner(), &ctx),
        Err(DomainError::DuplicateRequestId(stuck.clone())),
        "a free read cannot answer into a billable run either"
    );
    assert_eq!(h.transport.send_count(), 1, "nothing was sent under the taken id");
    assert_eq!(h.storage.get(CloudStateFile::PendingRuns), ledger, "the ledger was not touched");
    assert_eq!(service.run(&stuck).unwrap().job(), Some(&job("job_7")));
}

#[test]
fn a_lookup_naming_another_job_for_a_bound_request_is_flagged_not_written_over() {
    use crate::jobs::{PendingRun, PendingRunsDocument};
    use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};

    // A ledger written by a build that reused request ids: one id, two runs, the first bound.
    let h = Harness::new(1);
    let request_id = codepuppy_contracts::entities::RequestId::new("req_000000000001").unwrap();
    let run = |state| PendingRun {
        request_id: request_id.clone(),
        account: account(1),
        tool: FirstPartyCloudTool::Dispatch,
        idempotency_key: IdempotencyKey::for_request(&request_id),
        created_at: UtcTimestamp::from_epoch_millis(1),
        body_digest: Sha256Digest::hash_bytes(b"{}"),
        state,
        video: None,
        asked_by: Vec::new(),
        order: None,
        stop_wanted: false,
        caller: None,
        extra_callers: Vec::new(),
        attempts: 0,
        awaiting_handover: false,
        request_body: None,
        save_to: None,
        save_over: None,
        saved_file: None,
        local_failure: None,
        delivery_failed: false,
    };
    let accepted = PendingState::Accepted { job: job("job_7"), accepted_at: UtcTimestamp::from_epoch_millis(2) };
    let document = PendingRunsDocument {
        runs: vec![run(accepted.clone()), run(PendingState::PreCommitted)],
        ..PendingRunsDocument::default()
    };
    h.storage.put(CloudStateFile::PendingRuns, &serde_json::to_vec(&document).unwrap());
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.find(ReconcileFinding::Received { job: Some(job("job_8")) });

    let report = service.recover_on_startup(&h.ctx());

    assert!(report.reconciled.is_empty());
    assert_eq!(
        report.conflicts,
        vec![DomainError::JobConflict {
            request_id: request_id.clone(),
            bound: job("job_7"),
            reported: Some(job("job_8"))
        }]
    );
    assert_eq!(service.runs()[0].state, accepted, "the bound job is kept");
    assert_eq!(service.runs()[1].state, PendingState::PreCommitted);
    assert_eq!(h.transport.send_count(), 0);
}

/// What the cloud answers about `job` that is `status`.
fn said(name: &str, status: &str) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
    let body = format!(r#"{{"schema_version":1,"job_id":"{name}","status":"{status}","accepted":true}}"#);
    Ok(CloudAnswer::Body(body.into_bytes()))
}

#[test]
fn a_stop_is_on_record_before_it_leaves_and_counts_until_the_cloud_heard_it() {
    let (h, fixture, first) = (Harness::new(1), Fixture::new(), job("job_1"));
    let lost = || ambiguous(AmbiguousCause::Transport);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: first.clone() }));
    service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
    let is_stopping = |service: &CloudJobService| service.activity(&account(1))[0].is_stopping;
    assert!(!is_stopping(&service) && service.unwanted(&account(1)).is_empty());

    h.transport.answer(lost());
    h.transport.answer(lost());
    service.stop(&first, &fixture.planner(), &h.ctx()).unwrap();
    let at_send = h.transport.ledger_at_send.lock().unwrap()[1].clone().unwrap();
    assert!(String::from_utf8(at_send).unwrap().contains("\"stopWanted\": true"));

    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    assert!(is_stopping(&service) && service.unwanted(&account(2)).is_empty());
    assert_eq!(service.unwanted(&account(1)), std::slice::from_ref(&first), "also after a restart");
    // It was not heard: the job runs.
    h.transport.answer(lost());
    h.transport.answer(said("job_1", "running"));
    service.stop(&first, &fixture.planner(), &h.ctx()).unwrap();
    assert_eq!((service.unwanted(&account(1)), is_stopping(&service)), (vec![first.clone()], true));

    h.transport.answer(said("job_1", "cancelling"));
    service.stop(&first, &fixture.planner(), &h.ctx()).unwrap();
    assert_eq!((service.unwanted(&account(1)), is_stopping(&service)), (Vec::new(), true), "it has not ended yet");
    h.transport.answer(said("job_1", "cancelled"));
    service.query(&first, &fixture.planner(), &h.ctx()).unwrap();
    assert!(service.runs().is_empty() && !is_stopping(&service));
}

#[test]
fn a_refused_stop_waits_for_the_user_and_one_nobody_looked_at_is_told_again() {
    for (failure, is_told_again) in [
        (CloudFailure::Forbidden, false),
        (CloudFailure::InvalidRequest { code: None }, false),
        (CloudFailure::Unauthorized, true),
        (CloudFailure::RateLimited, true),
    ] {
        let (h, fixture, first) = (Harness::new(1), Fixture::new(), job("job_1"));
        let service = CloudJobService::load(h.storage.as_ref()).unwrap();
        h.transport.answer(Ok(CloudAnswer::Accepted { job: first.clone() }));
        service.dispatch(&dispatch_call(), &fixture.planner(), &h.ctx()).unwrap();
        h.transport.answer(Err(MutationFailure::Definite { error: failure.clone() }));
        service.stop(&first, &fixture.planner(), &h.ctx()).unwrap();
        let unwanted = service.unwanted(&account(1));
        assert_eq!(unwanted.is_empty(), !is_told_again, "{failure:?}");
        assert_eq!(service.activity(&account(1))[0].is_stopping, is_told_again, "{failure:?}");
        // Pressed again it counts again.
        service.want_stop(&first, &account(1)).unwrap();
        assert_eq!(service.unwanted(&account(1)), std::slice::from_ref(&first));
        assert_eq!(service.want_stop(&first, &account(2)), Err(DomainError::StaleEpoch));

        // The cloud does not know it any more: there is nothing to stop.
        h.transport.answer(Err(MutationFailure::Definite { error: CloudFailure::NotFound }));
        service.stop(&first, &fixture.planner(), &h.ctx()).unwrap();
        assert_eq!((service.runs().len(), service.unwanted(&account(1))), (1, Vec::new()));
    }
}

#[test]
fn i46_scoped_vision_call_reconciles_or_reports_lost_result_without_second_paid_post() {
    use codepuppy_contracts::primitives::Sha256Digest;

    let h = Harness::new(1);
    let fixture = Fixture::new();
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let scope = Sha256Digest::hash_bytes(b"ses_1:auto-vision:1:img_a");
    let mut call = CloudToolCall::new(FirstPartyCloudTool::Vision, br#"{"image":"QUJD"}"#.to_vec());
    call.caller = Some(scope);

    // 1st call loses its answer; immediate lookup is unreachable -> stays Unconfirmed.
    h.transport.answer(ambiguous(AmbiguousCause::Timeout));
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    let first = service.dispatch(&call, &fixture.planner(), &h.ctx()).unwrap();
    let req_id = h.transport.sent(0).request_id().clone();
    assert_eq!(first, DispatchOutcome::Unconfirmed { request_id: req_id.clone(), cause: AmbiguousCause::Timeout });

    // 2nd call with same scope reconciles read-only (0 extra POSTs) and learns server ran it (answer lost).
    h.transport.find(ReconcileFinding::Received { job: None });
    let second = service.dispatch(&call, &fixture.planner(), &h.ctx()).unwrap();
    assert_eq!(second, DispatchOutcome::ReceivedWithoutResult { request_id: req_id.clone() });
    assert_eq!(h.transport.send_count(), 1);
    assert_eq!(h.transport.lookup_count(), 2);

    // 3rd call (even after reload from disk) remembers LostResult and makes 0 POSTs and 0 lookups!
    let reloaded = CloudJobService::load(h.storage.as_ref()).unwrap();
    let third = reloaded.dispatch(&call, &fixture.planner(), &h.ctx()).unwrap();
    assert_eq!(third, DispatchOutcome::ReceivedWithoutResult { request_id: req_id });
    assert_eq!((h.transport.send_count(), h.transport.lookup_count()), (1, 2));

    // Another account is isolated and pays its own call.
    h.account.switch_to(2);
    h.transport.answer(Ok(CloudAnswer::Body(br#"{"text":"b"}"#.to_vec())));
    let b = reloaded.dispatch(&call, &fixture.planner(), &h.ctx()).unwrap();
    assert!(matches!(b, DispatchOutcome::Answered { .. }));
    assert_eq!(h.transport.send_count(), 2);
}

#[test]
fn i46_recorded_not_received_scoped_call_sends_again_and_does_not_count_as_paid_try() {
    use codepuppy_contracts::primitives::Sha256Digest;

    let h = Harness::new(1);
    let fixture = Fixture::new();
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let scope = Sha256Digest::hash_bytes(b"ses_1:auto-vision:1:img_not_rcvd");
    let mut call = CloudToolCall::new(FirstPartyCloudTool::Vision, br#"{"image":"QUJD"}"#.to_vec());
    call.caller = Some(scope);

    // 1st attempt loses answer; read-only lookup confirms the server NEVER received it (0 effects).
    h.transport.answer(ambiguous(AmbiguousCause::Timeout));
    h.transport.find(ReconcileFinding::NotReceived);
    let first = service.dispatch(&call, &fixture.planner(), &h.ctx()).unwrap();
    let req_id = h.transport.sent(0).request_id().clone();
    assert_eq!(first, DispatchOutcome::NotReceived { request_id: req_id.clone() });
    assert_eq!(
        service.run(&req_id).unwrap().attempts,
        0,
        "a recorded NotReceived try never arrived and must not count as a paid attempt"
    );

    // 2nd call with same scope MUST actually send (not return NotReceived forever) under the SAME request_id.
    h.transport.answer(Ok(CloudAnswer::Body(br#"{"text":"ok","model":"qwen","fallback_used":false}"#.to_vec())));
    let second = service.dispatch(&call, &fixture.planner(), &h.ctx()).unwrap();
    assert_eq!(h.transport.send_count(), 2, "recorded NotReceived scoped call must be sent on retry");
    assert_eq!(h.transport.sent(1).request_id(), &req_id, "must reuse original request_id");
    assert!(matches!(second, DispatchOutcome::Answered { .. }), "expected Answered, got {second:?}");
    assert!(service.runs().is_empty());

    // Same for JobDispatch: a recorded NotReceived attempt resets attempts to 0 so it never consumes budget.
    let dispatch = dispatch_call();
    h.transport.answer(ambiguous(AmbiguousCause::Timeout));
    h.transport.find(ReconcileFinding::NotReceived);
    let d1 = service.dispatch(&dispatch, &fixture.planner(), &h.ctx()).unwrap();
    let d_req = h.transport.sent(2).request_id().clone();
    assert_eq!(d1, DispatchOutcome::NotReceived { request_id: d_req.clone() });
    assert_eq!(service.run(&d_req).unwrap().attempts, 0, "NotReceived dispatch try must not count against budget");
}

#[test]
fn i46_post_answer_storage_failure_preserves_answer_heals_on_recovery_and_never_repays_after_restart() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use codepuppy_contracts::entities::{AccountEpoch, RequestId};
    use codepuppy_contracts::primitives::Sha256Digest;

    use crate::jobs::CloudContext;
    use crate::tools::DirectCloudHttpRequest;
    use crate::video_archive::{SourceRange, VideoAnswer};

    /// Storage double whose write can be armed to fail on the exact next write (after a 2xx answer).
    struct ToggleStorage {
        inner: Arc<super::MemoryStorage>,
        fail_next: AtomicBool,
    }
    impl crate::CloudStoragePorts for ToggleStorage {
        fn read(&self, file: CloudStateFile) -> Result<codepuppy_contracts::storage::RawReadOutcome, StorageFailure> {
            self.inner.read(file)
        }
        fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            if self.fail_next.swap(false, Ordering::SeqCst) {
                return Err(MutationFailure::definite(StorageFailure::Interrupted));
            }
            self.inner.write(file, bytes)
        }
    }
    /// Transport wrapper that arms `fail_next` RIGHT AFTER answering 2xx so pre-commit succeeds and post-answer fails.
    struct FailWriteAfterAnswer<'a> {
        inner: &'a super::ScriptedTransport,
        storage: &'a ToggleStorage,
        arm_once: AtomicBool,
        effects: AtomicUsize,
    }
    impl crate::CloudTransportPort for FailWriteAfterAnswer<'_> {
        fn send(&self, req: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
            self.send_observed(req).answer
        }
        fn send_observed(&self, req: &DirectCloudHttpRequest) -> crate::SendObservation {
            let obs = self.inner.send_observed(req);
            if obs.answer.is_ok() {
                self.effects.fetch_add(1, Ordering::SeqCst);
                if self.arm_once.swap(false, Ordering::SeqCst) {
                    self.storage.fail_next.store(true, Ordering::SeqCst);
                }
            }
            obs
        }
        fn reconcile_by_request_id(&self, epoch: AccountEpoch, req: &RequestId) -> ReconcileFinding {
            self.inner.reconcile_by_request_id(epoch, req)
        }
    }

    // 1. Synchronous paid tools (picture, reading a picture, search): answer is handed on despite failed write #2;
    //    after restart while unsaved, disk's PreCommitted request_id reconciles read-only (0 extra POSTs);
    //    when write works again, ledger heals to saved.
    for (tool, body) in [
        (FirstPartyCloudTool::ImageGenerate, br#"{"prompt":"cat"}"#.as_slice()),
        (FirstPartyCloudTool::Vision, br#"{"image":"QUJD"}"#.as_slice()),
        (FirstPartyCloudTool::WebSearch, br#"{"query":"rust"}"#.as_slice()),
    ] {
        let h = Harness::new(1);
        let fixture = Fixture::new();
        let storage = ToggleStorage { inner: Arc::clone(&h.storage), fail_next: AtomicBool::new(false) };
        let transport = FailWriteAfterAnswer {
            inner: &h.transport,
            storage: &storage,
            arm_once: AtomicBool::new(true),
            effects: AtomicUsize::new(0),
        };
        let service = CloudJobService::load(&storage).unwrap();
        let scope = Sha256Digest::hash_bytes(format!("scope:{tool:?}").as_bytes());
        let mut call = CloudToolCall::new(tool, body.to_vec());
        call.caller = Some(scope);
        let ctx = CloudContext {
            transport: &transport,
            storage: &storage,
            ids: &h.ids,
            clock: &h.clock,
            account: h.account.as_ref(),
        };

        h.transport.answer(Ok(CloudAnswer::Body(br#"{"ok":true}"#.to_vec())));
        let first = service.dispatch(&call, &fixture.planner(), &ctx).unwrap();
        assert!(matches!(first, DispatchOutcome::Answered { .. }), "{tool:?}: paid answer must never be thrown away");
        assert!(service.runs().is_empty(), "{tool:?}: memory ledger settled");
        assert!(service.snapshot().unsaved, "{tool:?}: marked unsaved after post-answer write failure");
        assert_eq!((h.transport.send_count(), transport.effects.load(Ordering::SeqCst)), (1, 1));

        // Simulate crash/restart BEFORE disk healed: disk still holds PreCommitted with req_1.
        let restarted = CloudJobService::load(&storage).unwrap();
        assert_eq!(restarted.runs().len(), 1, "{tool:?}: disk still holds pre-committed request id");
        let kept_id = restarted.runs()[0].request_id.clone();
        h.transport.find(ReconcileFinding::Received { job: None });
        let after_restart = restarted.dispatch(&call, &fixture.planner(), &ctx).unwrap();
        assert_eq!(after_restart, DispatchOutcome::ReceivedWithoutResult { request_id: kept_id });
        assert_eq!(
            (h.transport.send_count(), transport.effects.load(Ordering::SeqCst)),
            (1, 1),
            "{tool:?}: restart leads to read-only look-up, NEVER a second paid sending"
        );
        assert!(!restarted.snapshot().unsaved, "{tool:?}: write works again -> disk healed");
    }

    // 2. Accepted video job: post-answer write #2 fails -> Accepted job is handed on;
    //    same call again once write works again attaches in-flight job with 0 extra POSTs AND heals disk;
    //    crash/restart before heal -> PreCommitted reconciles read-only to job_v1 with 0 extra POSTs!
    let h = Harness::new(1);
    let storage = ToggleStorage { inner: Arc::clone(&h.storage), fail_next: AtomicBool::new(false) };
    let transport = FailWriteAfterAnswer {
        inner: &h.transport,
        storage: &storage,
        arm_once: AtomicBool::new(true),
        effects: AtomicUsize::new(0),
    };
    let service = CloudJobService::load(&storage).unwrap();
    let clip = b"clip.mp4";
    let digest = Sha256Digest::hash_bytes(clip);
    let mut consents = UploadConsentLedger::new();
    consents.grant(epoch(1), digest);
    let limits = CheckedLimits::locked().unwrap();
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let video_call =
        CloudToolCall::video_question("what?", None).with_cut(clip, SourceRange::new(0, 3000).unwrap()).unwrap();
    let ctx = CloudContext {
        transport: &transport,
        storage: &storage,
        ids: &h.ids,
        clock: &h.clock,
        account: h.account.as_ref(),
    };

    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_v1") }));
    let first_video = service.ask_video(&video_call, clip, &planner, &ctx).unwrap();
    assert_eq!(first_video, VideoAnswer::Running { job: job("job_v1") });
    assert!(service.snapshot().unsaved);
    assert_eq!((h.transport.send_count(), transport.effects.load(Ordering::SeqCst)), (1, 1));

    // Snapshot the unhealed disk bytes BEFORE live instance heals so restart-before-heal and live-heal
    // are tested on completely independent stores (OBS 1).
    let unhealed_bytes = h.storage.get(CloudStateFile::PendingRuns).expect("pre-committed run on disk");
    let crashed_storage = super::MemoryStorage::default();
    crashed_storage.put(CloudStateFile::PendingRuns, &unhealed_bytes);
    let crashed_ctx = CloudContext {
        transport: &transport,
        storage: &crashed_storage,
        ids: &h.ids,
        clock: &h.clock,
        account: h.account.as_ref(),
    };
    let restarted_video = CloudJobService::load(&crashed_storage).unwrap();
    h.transport.find(ReconcileFinding::Received { job: Some(job("job_v1")) });
    let after_restart = restarted_video.ask_video(&video_call, clip, &planner, &crashed_ctx).unwrap();
    assert_eq!(after_restart, VideoAnswer::Running { job: job("job_v1") });
    assert_eq!((h.transport.send_count(), transport.effects.load(Ordering::SeqCst)), (1, 1));

    // On the original live instance (whose `storage` was untouched by `restarted_video`!):
    // once storage works again, same call attaches AND heals disk; a subsequent restart needs 0 lookups!
    assert!(service.snapshot().unsaved, "live service is still unsaved before self-heal");
    let again = service.ask_video(&video_call, clip, &planner, &ctx).unwrap();
    assert_eq!(again, VideoAnswer::Running { job: job("job_v1") });
    assert!(!service.snapshot().unsaved, "same call once write works again must heal unsaved ledger");
    let restarted_after_heal = CloudJobService::load(&storage).unwrap();
    assert_eq!(
        restarted_after_heal.ask_video(&video_call, clip, &planner, &ctx).unwrap(),
        VideoAnswer::Running { job: job("job_v1") }
    );
    assert_eq!((h.transport.send_count(), transport.effects.load(Ordering::SeqCst)), (1, 1));
}

#[test]
fn i46_cancelled_call_skips_reconcile_lookup_and_keeps_run_unconfirmed() {
    use codepuppy_contracts::entities::{AccountEpoch, RequestId};

    use crate::jobs::CloudContext;
    use crate::tools::DirectCloudHttpRequest;

    struct CancelAfterSend<'a> {
        inner: &'a super::ScriptedTransport,
        signal: crate::CancelSignal,
    }
    impl crate::CloudTransportPort for CancelAfterSend<'_> {
        fn send(&self, req: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
            self.send_observed(req).answer
        }
        fn send_observed(&self, req: &DirectCloudHttpRequest) -> crate::SendObservation {
            let obs = self.inner.send_observed(req);
            // User cancels while the sent request is in flight / lost its answer.
            self.signal.cancel();
            obs
        }
        fn is_cancelled(&self) -> bool {
            self.signal.is_cancelled()
        }
        fn reconcile_by_request_id(&self, epoch: AccountEpoch, req: &RequestId) -> ReconcileFinding {
            self.inner.reconcile_by_request_id(epoch, req)
        }
    }

    let h = Harness::new(1);
    let fixture = Fixture::new();
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let transport = CancelAfterSend { inner: &h.transport, signal: crate::CancelSignal::new() };
    let ctx = CloudContext {
        transport: &transport,
        storage: h.storage.as_ref(),
        ids: &h.ids,
        clock: &h.clock,
        account: h.account.as_ref(),
    };
    h.transport.answer(ambiguous(AmbiguousCause::Timeout));
    let outcome = service.dispatch(&dispatch_call(), &fixture.planner(), &ctx).unwrap();
    let req_id = h.transport.sent(0).request_id().clone();
    assert_eq!(outcome, DispatchOutcome::Unconfirmed { request_id: req_id.clone(), cause: AmbiguousCause::Timeout });
    assert_eq!(h.transport.send_count(), 1);
    assert!(h.transport.lookups.lock().unwrap().is_empty(), "cancelled call must skip lookup");
    assert_eq!(service.runs().len(), 1, "already-sent call stays in the ledger");
    // Direct reconcile while cancelled also skips lookup and keeps the run.
    let rec = service.reconcile(&req_id, &ctx).unwrap();
    assert_eq!(rec, DispatchOutcome::Unconfirmed { request_id: req_id, cause: AmbiguousCause::Timeout });
    assert!(h.transport.lookups.lock().unwrap().is_empty());
}

#[test]
fn i46_image_delivery_claim_blocks_due_and_hurry_and_releases_on_panic() {
    let h = Harness::new(1);
    let fixture = Fixture::new();
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let body = serde_json::to_vec(&serde_json::json!({
        "width": 64,
        "height": 64,
        "artifacts": [{
            "schemaVersion": 1,
            "id": "art_panic_claim",
            "size": 3,
            "contentRef": { "kind": "http-stream", "url": "/v1/cloud/artifacts/art_panic_claim/content" }
        }]
    }))
    .unwrap();
    h.transport.answer(Ok(CloudAnswer::Body(body.clone())));
    let mut call = CloudToolCall::new(FirstPartyCloudTool::ImageGenerate, br#"{"prompt":"cat"}"#.to_vec());
    let folder = CanonicalDirectory::new("/tmp").unwrap();
    call.order = Some(TaskOrder { kind: None, folder, session: None, run: None });
    let answered = service.call(&call, crate::Hearer::Engine, &fixture.planner(), &h.ctx()).unwrap();
    let crate::CallAnswer { outcome: DispatchOutcome::Answered { request_id, .. }, claim, .. } = answered else {
        panic!("expected Answered")
    };
    assert!(claim.is_some(), "the call that paid for a file holds the claim on it without a gap");
    assert!(
        service.due_images(&account(1), h.clock.monotonic()).is_empty(),
        "busy image must not appear in due_images"
    );
    assert!(!service.hurry_request(&request_id), "hurry_request must refuse while delivery is busy");

    // A panic inside deliver_generated_image unwinds and drops DeliveryClaim, releasing busy!
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = service.deliver_generated_image::<()>(
            &request_id,
            epoch(1),
            &body,
            false,
            claim,
            &h.ctx(),
            |_| panic!("simulated panic in open_place"),
            |(), _, _| unreachable!(),
        );
    }));
    assert!(unwound.is_err());
    assert_eq!(service.due_images(&account(1), h.clock.monotonic()).len(), 1, "panic must release busy claim");
    assert!(service.hurry_request(&request_id), "hurry_request works again once busy claim unwound");
}

#[test]
fn i46_calls_that_never_leave_keep_their_reason_and_leave_no_ledger_row() {
    use crate::outcome::{CallCertainty, CloudCallFailure, CloudCallNext};
    use crate::video_archive::{SourceRange, VideoFailure, VideoState};
    use crate::{AdmissionSaid, CloudTransportPort, EnvelopeRefusal, SendObservation, TaskAdmission};
    use codepuppy_contracts::primitives::Sha256Digest;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Reason {
        SignedOut,
        RenewalRefused,
        NoNetwork,
        OverALimit,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Told {
        Refused { failure: CloudFailure, prior_unconfirmed: bool },
        NotReceived,
        TooLarge,
    }

    fn summarize(outcome: &Result<DispatchOutcome, DomainError>) -> Told {
        match outcome {
            Ok(DispatchOutcome::Refused { failure, prior_unconfirmed, .. }) => {
                Told::Refused { failure: failure.clone(), prior_unconfirmed: *prior_unconfirmed }
            }
            Ok(DispatchOutcome::NotReceived { .. }) => Told::NotReceived,
            Err(DomainError::Envelope(EnvelopeRefusal::TooLarge { .. })) => Told::TooLarge,
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    fn classify(tool: FirstPartyCloudTool, outcome: &Result<DispatchOutcome, DomainError>) -> CloudCallFailure {
        match outcome {
            Ok(o) => CloudCallFailure::from_dispatch(tool, o, false).unwrap(),
            Err(e) => CloudCallFailure::from_domain_error(e),
        }
    }

    let table: &[(Reason, Told, &str, bool, CloudCallNext)] = &[
        (
            Reason::SignedOut,
            Told::Refused { failure: CloudFailure::Unauthorized, prior_unconfirmed: false },
            "not-authenticated",
            false,
            CloudCallNext::CodepuppyAccess,
        ),
        (
            Reason::RenewalRefused,
            Told::Refused { failure: CloudFailure::Unauthorized, prior_unconfirmed: false },
            "not-authenticated",
            false,
            CloudCallNext::CodepuppyAccess,
        ),
        (Reason::NoNetwork, Told::NotReceived, "not-received", true, CloudCallNext::None),
        (Reason::OverALimit, Told::TooLarge, "envelope-too-large", false, CloudCallNext::None),
    ];

    struct NoLookup<'a>(&'a crate::tests::ScriptedTransport);
    impl CloudTransportPort for NoLookup<'_> {
        fn send(&self, req: &crate::DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
            self.0.send(req)
        }
        fn send_observed(&self, req: &crate::DirectCloudHttpRequest) -> SendObservation {
            self.0.send_observed(req)
        }
        fn looks_up_requests(&self) -> bool {
            false
        }
        fn reconcile_by_request_id(
            &self,
            _: codepuppy_contracts::entities::AccountEpoch,
            _: &codepuppy_contracts::entities::RequestId,
        ) -> ReconcileFinding {
            ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport }
        }
    }

    for (reason, expected_told, expected_code, expected_retryable, expected_next) in table {
        let h = Harness::new(1);
        let mut fixture = Fixture::new();
        let service = CloudJobService::load(h.storage.as_ref()).unwrap();

        let call = match reason {
            Reason::SignedOut => {
                h.account.becomes(1, None);
                h.transport.answer_observed(SendObservation {
                    answer: Err(MutationFailure::definite(CloudFailure::Unauthorized)),
                    retry_after_s: None,
                    never_sent: true,
                });
                CloudToolCall::new(FirstPartyCloudTool::WebSearch, br#"{"query":"q"}"#.to_vec())
            }
            Reason::RenewalRefused => {
                h.transport.answer_observed(SendObservation {
                    answer: Err(MutationFailure::definite(CloudFailure::Unauthorized)),
                    retry_after_s: None,
                    never_sent: true,
                });
                CloudToolCall::new(FirstPartyCloudTool::WebSearch, br#"{"query":"q"}"#.to_vec())
            }
            Reason::NoNetwork => {
                h.transport.answer_observed(SendObservation {
                    answer: Err(MutationFailure::Ambiguous {
                        correlation_id: String::from("req"),
                        cause: AmbiguousCause::Transport,
                    }),
                    retry_after_s: None,
                    never_sent: true,
                });
                CloudToolCall::new(FirstPartyCloudTool::WebSearch, br#"{"query":"q"}"#.to_vec())
            }
            Reason::OverALimit => {
                let huge = format!(r#"{{"kind":"research","input":{{"question":"{}"}}}}"#, "x".repeat(1_100_000));
                CloudToolCall::new(FirstPartyCloudTool::Dispatch, huge.into_bytes())
            }
        };

        let outcome = service.dispatch(&call, &fixture.planner(), &h.ctx());
        let classified = classify(call.tool, &outcome);
        assert_eq!(
            (
                summarize(&outcome),
                classified.certainty,
                classified.code.as_str(),
                classified.retryable,
                classified.next,
                service.runs().len(),
                CloudJobService::load(h.storage.as_ref()).unwrap().runs().len(),
            ),
            (expected_told.clone(), CallCertainty::NotRun, *expected_code, *expected_retryable, *expected_next, 0, 0,),
            "{reason:?}"
        );

        // Also check `JobDispatch` without lookup, free preflight (`AccountStatus`), and `start_video`:
        let no_lookup = NoLookup(&h.transport);
        let nl_ctx = crate::CloudContext { transport: &no_lookup, ..h.ctx() };
        let dcall = match reason {
            Reason::SignedOut | Reason::RenewalRefused => {
                h.transport.answer_observed(SendObservation {
                    answer: Err(MutationFailure::definite(CloudFailure::Unauthorized)),
                    retry_after_s: None,
                    never_sent: true,
                });
                dispatch_call()
            }
            Reason::NoNetwork => {
                for _ in 0..crate::DISPATCH_MAX_ATTEMPTS {
                    h.transport.answer_observed(SendObservation {
                        answer: Err(MutationFailure::Ambiguous {
                            correlation_id: String::from("req"),
                            cause: AmbiguousCause::Transport,
                        }),
                        retry_after_s: None,
                        never_sent: true,
                    });
                }
                dispatch_call()
            }
            Reason::OverALimit => call.clone(),
        };
        let d_out = service.dispatch(&dcall, &fixture.planner(), &nl_ctx);
        assert_eq!((summarize(&d_out), service.runs().len()), (expected_told.clone(), 0), "{reason:?} JobDispatch");

        match reason {
            Reason::SignedOut | Reason::RenewalRefused => {
                h.transport.answer_observed(SendObservation {
                    answer: Err(MutationFailure::definite(CloudFailure::Unauthorized)),
                    retry_after_s: None,
                    never_sent: true,
                });
                let status_call = CloudToolCall::new(FirstPartyCloudTool::AccountStatus, Vec::new());
                let status_out = service.dispatch(&status_call, &fixture.planner(), &h.ctx());
                assert_eq!(
                    (summarize(&status_out), TaskAdmission::from_outcome(status_out.as_ref()), service.runs().len()),
                    (
                        Told::Refused { failure: CloudFailure::Unauthorized, prior_unconfirmed: false },
                        AdmissionSaid::SignedOut,
                        0,
                    ),
                    "{reason:?} AccountStatus"
                );

                let clip = b"clip-bytes";
                fixture.consents.grant(epoch(1), Sha256Digest::hash_bytes(clip));
                h.transport.answer_observed(SendObservation {
                    answer: Err(MutationFailure::definite(CloudFailure::Unauthorized)),
                    retry_after_s: None,
                    never_sent: true,
                });
                let vcall = CloudToolCall::cut_video_question("what?", None, clip, SourceRange::new(0, 1_000).unwrap())
                    .unwrap();
                let video_out =
                    service.start_video(Sha256Digest::hash_bytes(b"v1"), &vcall, clip, &fixture.planner(), &h.ctx());
                assert_eq!(
                    (video_out, service.runs().len()),
                    (Err(DomainError::Refused(CloudFailure::Unauthorized)), 0),
                    "{reason:?} start_video"
                );
            }
            Reason::NoNetwork => {
                let clip = b"clip-bytes";
                fixture.consents.grant(epoch(1), Sha256Digest::hash_bytes(clip));
                h.transport.answer_observed(SendObservation {
                    answer: Err(MutationFailure::Ambiguous {
                        correlation_id: String::from("req"),
                        cause: AmbiguousCause::Transport,
                    }),
                    retry_after_s: None,
                    never_sent: true,
                });
                let vcall = CloudToolCall::cut_video_question("what?", None, clip, SourceRange::new(0, 1_000).unwrap())
                    .unwrap();
                let standing = service
                    .start_video(Sha256Digest::hash_bytes(b"v2"), &vcall, clip, &fixture.planner(), &h.ctx())
                    .unwrap();
                assert_eq!(standing.state, VideoState::NotReceived);
                assert_eq!(standing.into_tool_result(false, false), Err(VideoFailure::Unavailable));
                assert_eq!(service.runs().len(), 0);
            }
            Reason::OverALimit => {}
        }
    }

    // `resend_persisted` on an unconfirmed task when renewal is refused keeps the unconfirmed row
    // in the ledger while telling `Refused { failure: Unauthorized, prior_unconfirmed: true }`.

    let h = Harness::new(1);
    let fixture = Fixture::new();
    let no_lookup = NoLookup(&h.transport);
    let ctx = || crate::CloudContext { transport: &no_lookup, ..h.ctx() };
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    for _ in 0..crate::DISPATCH_MAX_ATTEMPTS {
        h.transport.answer(ambiguous(AmbiguousCause::Timeout));
    }
    let first = service.dispatch(&dispatch_call(), &fixture.planner(), &ctx()).unwrap();
    let DispatchOutcome::Unconfirmed { request_id, .. } = first else { panic!("expected Unconfirmed: {first:?}") };
    let reloaded = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer_observed(SendObservation {
        answer: Err(MutationFailure::definite(CloudFailure::Unauthorized)),
        retry_after_s: None,
        never_sent: true,
    });
    let resent = reloaded.resend_persisted(&request_id, &fixture.planner(), &ctx());
    assert_eq!(
        (summarize(&resent), reloaded.runs().len(), reloaded.runs()[0].attempts),
        (
            Told::Refused { failure: CloudFailure::Unauthorized, prior_unconfirmed: true },
            1,
            crate::DISPATCH_MAX_ATTEMPTS,
        ),
        "resend_persisted with refused renewal"
    );
}
