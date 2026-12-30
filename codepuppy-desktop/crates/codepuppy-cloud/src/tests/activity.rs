//! The ledger as one shared handle: a call that waits for the network holds nobody up, one request
//! id has one caller at a time, and what the cloud reports about a job reaches only its account.

use std::sync::mpsc;

use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};

use super::{Harness, account, epoch, job};
use crate::activity::{JobPhase, JobStatus, RunActivity, RunPhase, Standing, Stopping, listed};
use crate::delivery::Delivery;
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService, DispatchOutcome, PendingState, ReconcileFinding};
use crate::limits::CheckedLimits;
use crate::tools::{
    CloudRequestPlanner, CloudToolCall, DirectCloudHttpRequest, FirstPartyCloudTool, UploadConsentLedger,
};
use crate::{CloudContext, CloudTransportPort, Command, DomainError};

/// `value` of `vendor/alpha-platform/contracts/v1/fixtures/producer/cloud-job-status.json`, without
/// its artifact descriptors, with the status and job a test asks for.
fn status(id: &str, phase: &str) -> Vec<u8> {
    let value = serde_json::json!({
        "schema_version": 1, "job_id": id, "status": phase, "autonomy": "pipeline", "kind": "code-review",
        "progress": { "phase": phase }, "artifact_ids": [], "result": { "summary": "ok" }, "error": null,
    });
    serde_json::to_vec(&value).unwrap()
}

fn review() -> CloudToolCall {
    CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec())
}

fn accepted(h: &Harness, service: &CloudJobService, id: &str) {
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job(id) }));
    service.dispatch(&review(), &CloudRequestPlanner::new(&limits, &consents), &h.ctx()).unwrap();
}

#[test]
fn a_status_answer_is_decoded_from_the_contract_sample() {
    let decoded = JobStatus::decode(&status("job_fixture1", "completed")).unwrap();
    assert_eq!((decoded.job, decoded.phase), (job("job_fixture1"), JobPhase::Completed));
    assert_eq!(decoded.result.as_deref(), Some(br#"{"summary":"ok"}"#.as_slice()));
    let unknown_phase = JobStatus::decode(&status("job_fixture1", "dreaming"));
    assert_eq!(unknown_phase, Err(DomainError::ContractIncompatible));
    assert_eq!(JobStatus::decode(b"{}"), Err(DomainError::ContractIncompatible));
}

/// What a job says in words is its last answer, the document it wrote, or the result when that is a text.
#[test]
fn the_words_of_a_result_are_its_answer_with_the_sources_it_goes_back_to() {
    let status = |result: serde_json::Value| {
        let value =
            serde_json::json!({ "schema_version": 1, "job_id": "job_1", "status": "completed", "result": result });
        JobStatus::decode(value.to_string().as_bytes()).unwrap()
    };
    let said = |result| status(result).answer();
    assert_eq!(said(serde_json::json!({ "finalAnswer": "# 结论", "docs": "x" })).as_deref(), Some("# 结论"));
    assert_eq!(said(serde_json::json!({ "docs": "# 文档" })).as_deref(), Some("# 文档"));
    assert_eq!(said(serde_json::json!("只有一句话")).as_deref(), Some("只有一句话"));
    for silent in [serde_json::json!({ "summary": "ok" }), serde_json::json!({ "docs": "" }), serde_json::Value::Null] {
        assert_eq!(said(silent), None);
    }
    for (kind, answer) in [("code-review", "findings"), ("bugfix", "patch"), ("migration", "result")] {
        assert_eq!(said(serde_json::json!({ "kind": kind, (answer): "words" })).as_deref(), Some("words"));
    }
    let sources = serde_json::json!(["https://a.test/1", "https://a.test/2"]);
    let found = |answer: &str| serde_json::json!({ "finalAnswer": answer, "citations": sources });
    let document = status(found("See https://a.test/1.\n")).document();
    assert_eq!(document.as_deref(), Some("See https://a.test/1.\n\n---\n\n- <https://a.test/2>\n"));
    let named = "https://a.test/1 https://a.test/2";
    assert_eq!(status(found(named)).document().as_deref(), Some(named));
}

/// The answers of the producer to `POST /v1/jobs/:id/cancel` (`fixtures/producer/cloud-job-cancel-result.json`), and
/// what is known without one.
#[test]
fn a_request_to_stop_is_accepted_too_late_or_unknown() {
    let sample = include_str!(
        "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/cloud-job-cancel-result.json"
    );
    let sample: serde_json::Value = serde_json::from_str(sample).unwrap();
    let request_id = codepuppy_contracts::entities::RequestId::new("req_stop").unwrap();
    let answered = |body: serde_json::Value| {
        Stopping::of(&DispatchOutcome::Answered { request_id: request_id.clone(), body: body.to_string().into_bytes() })
    };
    assert_eq!(answered(sample["value"].clone()), Stopping::Accepted);
    let mut late = sample["value"].clone();
    late["accepted"] = serde_json::json!(false);
    for (phase, said) in
        [("completed", Stopping::Ended), ("failed", Stopping::Ended), ("cancelled", Stopping::Accepted)]
    {
        late["status"] = serde_json::json!(phase);
        assert_eq!(answered(late.clone()), said, "{phase}");
    }
    assert_eq!(answered(serde_json::json!({ "other": 1 })), Stopping::Unknown);
    let refused = DispatchOutcome::Refused { request_id, failure: CloudFailure::NotFound, prior_unconfirmed: false };
    assert_eq!(Stopping::of(&refused), Stopping::Refused(CloudFailure::NotFound));
}

#[test]
fn a_running_job_shows_its_phase_and_a_finished_one_leaves_the_ledger_but_stays_listed() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    accepted(&h, &service, "job_1");
    assert_eq!(service.activity(&account(1))[0].phase, RunPhase::Accepted);

    h.transport.answer(Ok(CloudAnswer::Body(status("job_1", "running"))));
    assert_eq!(service.query(&job("job_1"), &planner, &h.ctx()).unwrap().phase, JobPhase::Running);
    assert_eq!(service.activity(&account(1))[0].phase, RunPhase::Job(JobPhase::Running));
    assert_eq!(service.runs().len(), 1);

    h.transport.answer(Ok(CloudAnswer::Body(status("job_1", "completed"))));
    service.query(&job("job_1"), &planner, &h.ctx()).unwrap();
    assert!(service.runs().is_empty());
    assert!(!h.storage.text(CloudStateFile::PendingRuns).contains("job_1"));
    let shown = service.activity(&account(1));
    assert_eq!((shown.len(), shown[0].phase), (1, RunPhase::Job(JobPhase::Completed)));
    assert!(service.activity(&account(2)).is_empty(), "another account sees none of it");

    h.transport.answer(Err(MutationFailure::definite(CloudFailure::NotFound)));
    let gone = service.query(&job("job_9"), &planner, &h.ctx());
    assert_eq!(gone, Err(DomainError::Refused(CloudFailure::NotFound)));
}

#[test]
fn a_status_that_arrives_after_an_account_switch_changes_nothing() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    accepted(&h, &service, "job_a");
    h.account.switch_to(2);
    assert_eq!(service.record_status(&status("job_a", "completed"), &h.ctx()), Err(DomainError::StaleEpoch));
    assert_eq!(service.runs()[0].job(), Some(&job("job_a")));
    assert_eq!((service.activity(&account(2)).len(), service.activity(&account(1)).len()), (0, 1));
    // Back, its account hears it.
    h.account.becomes(3, Some(account(1)));
    service.record_status(&status("job_a", "completed"), &h.ctx()).unwrap();
    assert_eq!(service.activity(&account(1))[0].phase, RunPhase::Job(JobPhase::Completed));
}

/// Holds every send and lookup until the test lets it go.
pub(super) struct Held<'a> {
    inner: &'a dyn CloudTransportPort,
    entered: mpsc::SyncSender<()>,
    release: std::sync::Mutex<mpsc::Receiver<()>>,
}

impl<'a> Held<'a> {
    pub fn new(inner: &'a dyn CloudTransportPort, entered: mpsc::SyncSender<()>, release: mpsc::Receiver<()>) -> Self {
        Self { inner, entered, release: std::sync::Mutex::new(release) }
    }

    fn wait(&self) {
        self.entered.send(()).unwrap();
        self.release.lock().unwrap().recv().unwrap();
    }
}

impl CloudTransportPort for Held<'_> {
    fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
        self.wait();
        self.inner.send(request)
    }

    fn reconcile_by_request_id(
        &self,
        epoch: codepuppy_contracts::entities::AccountEpoch,
        request: &codepuppy_contracts::entities::RequestId,
    ) -> ReconcileFinding {
        self.wait();
        self.inner.reconcile_by_request_id(epoch, request)
    }
}

#[test]
fn a_dispatch_that_waits_for_the_network_blocks_neither_readers_nor_an_account_change() {
    let h = Harness::new(1);
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let (entered, waits) = mpsc::sync_channel(1);
    let (release, released) = mpsc::channel();
    let held = Held::new(&h.transport, entered, released);
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_a") }));

    let outcome = std::thread::scope(|scope| {
        let worker = service.clone();
        let sending = scope.spawn(|| {
            let ctx = CloudContext { transport: &held, ..h.ctx() };
            let worker = worker;
            worker.dispatch(&review(), &CloudRequestPlanner::new(&limits, &consents), &ctx)
        });
        waits.recv().unwrap();
        // The request is on its way. Its run is already listed, and nobody else may take it up.
        let run = service.runs().remove(0);
        assert_eq!(run.state, PendingState::PreCommitted);
        assert_eq!(service.activity(&account(1))[0].phase, RunPhase::Unconfirmed);
        assert_eq!(service.reconcile(&run.request_id, &h.ctx()), Err(DomainError::InvalidState));
        assert_eq!(service.recover_on_startup(&h.ctx()).reconciled, []);
        // The account changes while the cloud has not answered.
        h.account.switch_to(2);
        service.apply(Command::AccountChanged(epoch(2)), &h.ctx()).unwrap();
        release.send(()).unwrap();
        sending.join().unwrap()
    });

    assert!(matches!(outcome, Ok(DispatchOutcome::DiscardedStaleEpoch { .. })), "{outcome:?}");
    assert_eq!(service.runs()[0].job(), Some(&job("job_a")), "it says what A started");
    assert!(service.activity(&account(2)).is_empty());
    assert_eq!((h.transport.send_count(), h.transport.lookup_count()), (1, 0));
}

#[test]
fn an_ambiguous_dispatch_is_charged_once_however_often_it_is_looked_up() {
    let h = Harness::new(1);
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let lost = || MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Timeout };
    h.transport.answer(Err(lost()));
    for _ in 0..3 {
        h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    }
    service.dispatch(&review(), &CloudRequestPlanner::new(&limits, &consents), &h.ctx()).unwrap();
    for request in service.unknown(&account(1)).into_iter().cycle().take(2) {
        assert!(matches!(service.reconcile(&request, &h.ctx()), Ok(DispatchOutcome::Unconfirmed { .. })));
    }
    assert_eq!((h.transport.send_count(), h.transport.lookup_count()), (1, 3));
    assert_eq!(service.activity(&account(1))[0].phase, RunPhase::Unconfirmed);
}

/// What the title bar lists: tasks that go on, the first one first, and those that ended in the last ten minutes, the
/// last one first. A finished task goes on until its files are here, and a call that is answered at once is none.
#[test]
fn a_task_is_listed_while_it_goes_on_and_ten_minutes_after() {
    use codepuppy_contracts::entities::RequestId;
    use codepuppy_contracts::primitives::UtcTimestamp;

    let at = UtcTimestamp::from_epoch_millis;
    let run = |id: &str, tool, phase, delivery, began: i64, ended: Option<i64>| RunActivity {
        request_id: RequestId::new(id).unwrap(),
        tool,
        job: (tool == FirstPartyCloudTool::Dispatch).then(|| job(id)),
        created_at: at(began),
        ended_at: ended.map(at),
        delivery,
        ..a_run(phase)
    };
    let task = |id: &str, phase, delivery, began, ended| {
        run(id, FirstPartyCloudTool::Dispatch, RunPhase::Job(phase), delivery, began, ended)
    };
    let (now, minute) = (100 * 60_000, 60_000);
    let runs = vec![
        task("later", JobPhase::Running, None, now - minute, None),
        task("done", JobPhase::Completed, Some(Delivery::Saved), 0, Some(now - 9 * minute)),
        task("long-over", JobPhase::Failed, None, 0, Some(now - 10 * minute)),
        run("search", FirstPartyCloudTool::WebSearch, RunPhase::Answered, None, now, None),
        task("fetching", JobPhase::Completed, Some(Delivery::Fetching), 0, Some(now - 20 * minute)),
        task("failed", JobPhase::Failed, None, 0, Some(now - minute)),
    ];
    let left: Vec<_> = listed(runs, at(now), |_| false)
        .into_iter()
        .map(|(run, it)| (run.request_id.as_str().to_owned(), it))
        .collect();
    let right = [
        ("fetching", Standing::Running),
        ("later", Standing::Running),
        ("failed", Standing::Failed),
        ("done", Standing::Done),
    ];
    assert_eq!(left, right.map(|(id, standing)| (id.to_owned(), standing)));
}

/// Whoever told the cloud to stop a task sees at once that it was heard here, and cannot tell it a second time.
#[test]
fn a_task_that_was_told_to_stop_waits_for_that_in_the_list() {
    use codepuppy_contracts::primitives::UtcTimestamp;

    let now = UtcTimestamp::from_epoch_millis(0);
    let stands = |phase, asked: &str| {
        let listed = listed(vec![a_run(phase)], now, |job| job.as_str() == asked);
        listed.iter().map(|(run, standing)| (*standing, run.may_be_stopped())).collect::<Vec<_>>()
    };
    for (phase, before, after) in [
        (JobPhase::Queued, Standing::Waiting, Standing::Waiting),
        (JobPhase::Running, Standing::Running, Standing::Waiting),
        (JobPhase::Blocked, Standing::Blocked, Standing::Waiting),
    ] {
        assert_eq!(stands(RunPhase::Job(phase), "job_2"), [(before, true)], "{phase:?}");
        assert_eq!(stands(RunPhase::Job(phase), "job_1"), [(after, false)], "{phase:?}");
    }
    assert_eq!(stands(RunPhase::Job(JobPhase::Cancelled), "job_1"), [(Standing::Cancelled, false)]);
}

/// Each state of a job and of its files means one thing to the user (`cloudRunActivity`), and only what the cloud still
/// works on can be stopped.
#[test]
fn how_a_run_stands_is_read_off_its_job_and_its_files() {
    let stands = |phase, delivery, is_stopping| {
        let run = RunActivity { delivery, is_stopping, ..a_run(phase) };
        (run.standing(), run.may_be_stopped())
    };
    for (phase, delivery, is_stopping, right) in [
        (RunPhase::Unconfirmed, None, false, (Standing::Waiting, false)),
        (RunPhase::NotReceived, None, false, (Standing::Failed, false)),
        (RunPhase::Accepted, None, false, (Standing::Waiting, true)),
        (RunPhase::Job(JobPhase::Queued), None, false, (Standing::Waiting, true)),
        (RunPhase::Job(JobPhase::Running), None, false, (Standing::Running, true)),
        (RunPhase::Job(JobPhase::Running), None, true, (Standing::Waiting, false)),
        (RunPhase::Job(JobPhase::Blocked), None, false, (Standing::Blocked, true)),
        (RunPhase::Job(JobPhase::Cancelling), None, false, (Standing::Waiting, false)),
        (RunPhase::Job(JobPhase::Cancelled), None, false, (Standing::Cancelled, false)),
        (RunPhase::Job(JobPhase::Failed), Some(Delivery::Gone), false, (Standing::Failed, false)),
        (RunPhase::Job(JobPhase::Completed), Some(Delivery::Retrying), false, (Standing::Running, false)),
        (RunPhase::Job(JobPhase::Completed), Some(Delivery::Failed), false, (Standing::Failed, false)),
        (RunPhase::Job(JobPhase::Completed), Some(Delivery::Saved), false, (Standing::Done, false)),
    ] {
        assert_eq!(stands(phase, delivery, is_stopping), right, "{phase:?} {delivery:?}");
    }
}

pub(super) fn a_run(phase: RunPhase) -> RunActivity {
    use codepuppy_contracts::entities::RequestId;
    use codepuppy_contracts::primitives::UtcTimestamp;

    RunActivity {
        request_id: RequestId::new("run").unwrap(),
        account: account(1),
        tool: FirstPartyCloudTool::Dispatch,
        job: Some(job("job_1")),
        phase,
        kind: None,
        created_at: UtcTimestamp::from_epoch_millis(0),
        order: None,
        request_body: None,
        failure: None,
        ended_at: None,
        delivery: None,
        answer: None,
        saved_files: Vec::new(),
        is_stopping: false,
    }
}
