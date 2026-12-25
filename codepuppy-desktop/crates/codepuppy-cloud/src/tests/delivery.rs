//! What a task made stays on record until it is saved where it was ordered for.

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use serde_json::{Value, json};

use super::{Harness, epoch, job};
use crate::activity::{JobPhase, RunPhase};
use crate::delivery::{Attempt, Delivery};
use crate::jobs::{CloudAnswer, CloudJobService, DispatchOutcome};
use crate::limits::CheckedLimits;
use crate::tasks::TaskOrder;
use crate::tools::{CloudRequestPlanner, CloudRoute, CloudToolCall, FirstPartyCloudTool, UploadConsentLedger};
use crate::{Command, DomainError};

fn order() -> TaskOrder {
    let folder = CanonicalDirectory::new("/work/notes").unwrap();
    TaskOrder { kind: Some(String::from("research")), folder, session: None }
}

fn status(phase: &str, result: &Value) -> Vec<u8> {
    let value = json!({
        "schema_version": 1, "job_id": "job_1", "status": phase, "autonomy": "pipeline", "kind": "research",
        "progress": { "phase": phase }, "artifact_ids": [], "result": result, "error": null,
    });
    serde_json::to_vec(&value).unwrap()
}

fn asks<T>(ask: impl FnOnce(&CloudRequestPlanner<'_>) -> T) -> T {
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    ask(&CloudRequestPlanner::new(&limits, &consents))
}

/// A ledger with the ordered task `job_1`, which ended as `phase` with `result`.
fn ended(h: &Harness, phase: &str, result: &Value) -> CloudJobService {
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_1") }));
    let call = CloudToolCall {
        order: Some(order()),
        ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"research"}"#.to_vec())
    };
    let sent = asks(|planner| service.dispatch(&call, planner, &h.ctx())).unwrap();
    assert!(matches!(sent, DispatchOutcome::Accepted { .. }));
    assert_eq!(service.activity(epoch(1))[0].order, Some(order()));
    service.record_status(&status(phase, result), &h.ctx()).unwrap();
    service
}

#[test]
fn a_task_that_ended_is_due_until_its_files_are_saved_also_over_a_restart() {
    let h = Harness::new(1);
    assert!(!ended(&h, "completed", &json!({ "summary": "ok" })).ended_earlier(&job("job_1")));
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    assert!(service.runs().is_empty() && service.ended_earlier(&job("job_1")));
    let due = service.due(epoch(1), h.clock.monotonic());
    assert_eq!((due.len(), &due[0].job, &due[0].order), (1, &job("job_1"), &order()));
    let shown = &service.activity(epoch(1))[0];
    assert_eq!((shown.phase, shown.delivery), (RunPhase::Job(JobPhase::Completed), Some(Delivery::Fetching)));
    assert_eq!(shown.kind.as_deref(), Some("research"), "what it is called is known without the cloud");

    service.attempted(&job("job_1"), Attempt::Saved, h.clock.monotonic(), h.storage.as_ref());
    assert!(service.due(epoch(1), h.clock.monotonic()).is_empty());
    assert_eq!(service.activity(epoch(1))[0].delivery, Some(Delivery::Saved));
    assert!(!h.storage.text(CloudStateFile::PendingRuns).contains("job_1"));
}

#[test]
fn files_nobody_answered_for_are_asked_for_soon_then_seldom_and_at_once_when_the_user_says_so() {
    let h = Harness::new(1);
    let service = ended(&h, "completed", &Value::Null);
    let mut waited = Vec::new();
    for _ in 0..6 {
        service.attempted(&job("job_1"), Attempt::Unanswered, h.clock.monotonic(), h.storage.as_ref());
        let mut seconds = 0;
        while service.due(epoch(1), h.clock.monotonic()).is_empty() {
            h.clock.advance_millis(1_000);
            seconds += 1;
        }
        waited.push(seconds);
    }
    assert_eq!(waited, [1, 2, 4, 8, 120, 120]);
    assert_eq!(service.activity(epoch(1))[0].delivery, Some(Delivery::Retrying));
    service.attempted(&job("job_1"), Attempt::Unanswered, h.clock.monotonic(), h.storage.as_ref());
    assert!(service.due(epoch(1), h.clock.monotonic()).is_empty());
    assert!(service.hurry(&job("job_1")));
    assert_eq!(service.due(epoch(1), h.clock.monotonic()).len(), 1);
    assert_eq!(h.transport.sent_on(CloudRoute::JobDispatch), 1, "it is never sent anew");
}

#[test]
fn files_that_were_not_to_be_had_are_fetched_again_when_the_user_says_so() {
    let h = Harness::new(1);
    let service = ended(&h, "completed", &Value::Null);
    service.attempted(&job("job_1"), Attempt::Failed, h.clock.monotonic(), h.storage.as_ref());
    assert_eq!(service.activity(epoch(1))[0].delivery, Some(Delivery::Failed));
    assert!(service.due(epoch(1), h.clock.monotonic()).is_empty());
    assert!(service.hurry(&job("job_1")));
    let due = service.due(epoch(1), h.clock.monotonic());
    assert_eq!((due.len(), &due[0].order), (1, &order()));
    assert_eq!((service.activity(epoch(1)).len(), service.hurry(&job("job_2"))), (1, false));
}

#[test]
fn a_task_the_cloud_does_not_know_any_more_is_over() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_1") }));
    let call = CloudToolCall {
        order: Some(order()),
        ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"research"}"#.to_vec())
    };
    asks(|planner| service.dispatch(&call, planner, &h.ctx())).unwrap();
    service.lost(&job("job_1"), &h.ctx()).unwrap();
    assert!(service.pollable(epoch(1)).is_empty() && service.due(epoch(1), h.clock.monotonic()).is_empty());
    let shown = &service.activity(epoch(1))[0];
    assert_eq!((shown.phase, shown.delivery), (RunPhase::Job(JobPhase::Failed), Some(Delivery::Failed)));
    assert_eq!(service.lost(&job("job_1"), &h.ctx()), Err(DomainError::UnknownJob));
}

#[test]
fn a_failed_task_says_why_and_another_account_sees_none_of_it() {
    let h = Harness::new(1);
    let service = ended(&h, "failed", &json!({ "failure_code": "account_wallet_insufficient" }));
    let shown = &service.activity(epoch(1))[0];
    assert_eq!(shown.failure.as_deref(), Some("account_wallet_insufficient"));
    assert_eq!(shown.phase, RunPhase::Job(JobPhase::Failed));
    h.account.switch_to(2);
    service.apply(Command::AccountChanged(epoch(2)), &h.ctx()).unwrap();
    assert!(service.activity(epoch(2)).is_empty() && service.due(epoch(2), h.clock.monotonic()).is_empty());
    // A text is no code.
    let service = ended(&Harness::new(1), "failed", &json!({ "failure_code": "It broke." }));
    assert_eq!(service.activity(epoch(1))[0].failure, None);
}

#[test]
fn what_a_job_made_is_listed_with_its_descriptions() {
    // `artifacts[0]` of `vendor/alpha-platform/contracts/v1/fixtures/producer/artifact-list.json`.
    let review = json!({
        "schemaVersion": 1, "id": "art_job_fixture1_0_deadbeef", "source": "cloud", "name": "review.md", "size": 12,
        "claimedMime": "text/markdown", "sha256": "a".repeat(64), "trust": "sandboxed", "role": "primary",
        "contentRef": { "kind": "http-stream", "auth": "bearer",
                        "url": "/v1/cloud/artifacts/art_job_fixture1_0_deadbeef/content" },
        "verification": { "status": "verified" },
    });
    let h = Harness::new(1);
    let list = json!({ "schema_version": 1, "job_id": "job_1", "artifacts": [review, { "name": "lost.md" }] });
    h.transport.answer(Ok(CloudAnswer::Body(serde_json::to_vec(&list).unwrap())));
    let service = CloudJobService::default();
    let made = asks(|planner| service.made(&job("job_1"), planner, &h.ctx())).unwrap();
    assert_eq!((made[0].name.as_str(), &made[0].descriptor), ("review.md", &review));
    assert_eq!(made[0].artifact.as_ref().map(crate::ArtifactRef::id), Some("art_job_fixture1_0_deadbeef"));
    assert_eq!((made[1].name.as_str(), &made[1].artifact), ("lost.md", &None));

    h.transport
        .answer(Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Timeout }));
    let lost = asks(|planner| service.made(&job("job_1"), planner, &h.ctx()));
    assert_eq!(lost, Err(DomainError::Unreachable));
}
