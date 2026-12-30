//! What a task made stays on record until it is saved where it was ordered for.

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, SessionId};
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Sha256Digest};
use codepuppy_contracts::storage::StorageFailure;
use serde_json::{Value, json};

use super::{Harness, account, epoch, job};
use crate::activity::{JobPhase, RunPhase};
use crate::delivery::{
    Attempt, Delivery, DeliveryOrder, DiskFailure, FileBytes, FileDeliveryAction, FileDeliveryState, FileSpec,
    FileStep, FolderStep, LocalIoFailure, ObservedFile, RunDelivery, RunFolderPort, RunOpenError, TrackedFile,
    decide_file_delivery, deliver_answer, deliver_file,
};
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService, DispatchOutcome};
use crate::limits::CheckedLimits;
use crate::tasks::TaskOrder;
use crate::tools::{CloudRequestPlanner, CloudRoute, CloudToolCall, FirstPartyCloudTool, UploadConsentLedger};
use crate::{CloudContext, DomainError, Hearer, RunReturn};

fn order() -> TaskOrder {
    let folder = CanonicalDirectory::new("/work/notes").unwrap();
    TaskOrder { kind: Some(String::from("research")), folder, session: None, run: None }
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
    ended_for(h, order(), phase, result)
}

fn ended_for(h: &Harness, order: TaskOrder, phase: &str, result: &Value) -> CloudJobService {
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_1") }));
    let call = CloudToolCall {
        order: Some(order.clone()),
        ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"research"}"#.to_vec())
    };
    let sent = asks(|planner| service.dispatch(&call, planner, &h.ctx())).unwrap();
    assert!(matches!(sent, DispatchOutcome::Accepted { .. }));
    assert_eq!(service.activity(&account(1))[0].order, Some(order));
    service.record_status(&status(phase, result), &h.ctx()).unwrap();
    service
}

#[test]
fn a_task_that_ended_is_due_until_its_files_are_saved_also_over_a_restart() {
    let h = Harness::new(1);
    assert!(!ended(&h, "completed", &json!({ "summary": "ok" })).ended_earlier(&job("job_1")));
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    assert!(service.runs().is_empty() && service.ended_earlier(&job("job_1")));
    let due = service.due(&account(1), h.clock.monotonic());
    assert_eq!((due.len(), &due[0].job, &due[0].order), (1, &job("job_1"), &order()));
    let shown = &service.activity(&account(1))[0];
    assert_eq!((shown.phase, shown.delivery), (RunPhase::Job(JobPhase::Completed), Some(Delivery::Fetching)));
    assert_eq!(shown.kind.as_deref(), Some("research"), "what it is called is known without the cloud");

    service
        .attempted(&job("job_1"), epoch(1), Attempt::Saved, h.clock.monotonic(), h.account.as_ref(), h.storage.as_ref())
        .unwrap();
    assert!(service.due(&account(1), h.clock.monotonic()).is_empty());
    assert_eq!(service.activity(&account(1))[0].delivery, Some(Delivery::Saved));
    assert!(!h.storage.text(CloudStateFile::PendingRuns).contains("job_1"));
}

/// A chat goes on with what it ordered once that is here, and nobody but the account that paid for it. A form has no
/// chat, and one whose files are not here has nothing to go on with.
#[test]
fn a_task_of_a_chat_waits_for_it_once_its_files_are_here_also_over_a_restart() {
    let h = Harness::new(1);
    let service = ended(&h, "failed", &Value::Null);
    let attempted = |service: &CloudJobService, attempt| {
        let now = h.clock.monotonic();
        service.attempted(&job("job_1"), epoch(1), attempt, now, h.account.as_ref(), h.storage.as_ref()).unwrap();
    };
    attempted(&service, Attempt::Saved);
    assert_eq!(service.returns(&account(1)), [], "nobody waits for the task of a form");

    let session = SessionId::new("ses_1").unwrap();
    let service = ended_for(&h, TaskOrder { session: Some(session.clone()), ..order() }, "failed", &Value::Null);
    attempted(&service, Attempt::Unanswered);
    assert_eq!(service.returns(&account(1)), []);
    attempted(&service, Attempt::Saved);

    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let [back] = <[RunReturn; 1]>::try_from(service.returns(&account(1))).unwrap();
    assert_eq!((&back.session, &back.folder, &back.job), (&session, &order().folder, &job("job_1")));
    // It made nothing, and how it ended is what the chat goes on with.
    assert_eq!(back.saved_in(), [".codepuppy", "runs", "job_1"]);
    assert_eq!(back.files, ["status.json"]);
    assert_eq!(service.returns(&account(2)), []);

    let engine = EngineGeneration::new(1);
    service.back_answered(&job("job_1"), engine, true, h.clock.monotonic(), h.storage.as_ref());
    assert_eq!(service.returns(&account(1)), []);
    assert_eq!(CloudJobService::load(h.storage.as_ref()).unwrap().returns(&account(1)), []);
}

#[test]
fn files_nobody_answered_for_are_asked_for_soon_then_seldom_and_at_once_when_the_user_says_so() {
    let h = Harness::new(1);
    let service = ended(&h, "completed", &Value::Null);
    let mut waited = Vec::new();
    for _ in 0..6 {
        service
            .attempted(
                &job("job_1"),
                epoch(1),
                Attempt::Unanswered,
                h.clock.monotonic(),
                h.account.as_ref(),
                h.storage.as_ref(),
            )
            .unwrap();
        let mut seconds = 0;
        while service.due(&account(1), h.clock.monotonic()).is_empty() {
            h.clock.advance_millis(1_000);
            seconds += 1;
        }
        waited.push(seconds);
    }
    assert_eq!(waited, [1, 2, 4, 8, 120, 120]);
    assert_eq!(service.activity(&account(1))[0].delivery, Some(Delivery::Retrying));
    service
        .attempted(
            &job("job_1"),
            epoch(1),
            Attempt::Unanswered,
            h.clock.monotonic(),
            h.account.as_ref(),
            h.storage.as_ref(),
        )
        .unwrap();
    assert!(service.due(&account(1), h.clock.monotonic()).is_empty());
    assert!(service.hurry(&job("job_1")));
    assert_eq!(service.due(&account(1), h.clock.monotonic()).len(), 1);
    assert_eq!(h.transport.sent_on(CloudRoute::JobDispatch), 1, "it is never sent anew");
}

#[test]
fn files_that_were_not_to_be_had_are_fetched_again_when_the_user_says_so() {
    let h = Harness::new(1);
    let service = ended(&h, "completed", &Value::Null);
    service
        .attempted(
            &job("job_1"),
            epoch(1),
            Attempt::Failed,
            h.clock.monotonic(),
            h.account.as_ref(),
            h.storage.as_ref(),
        )
        .unwrap();
    assert_eq!(service.activity(&account(1))[0].delivery, Some(Delivery::Failed));
    assert!(service.due(&account(1), h.clock.monotonic()).is_empty());
    assert!(service.hurry(&job("job_1")));
    let due = service.due(&account(1), h.clock.monotonic());
    assert_eq!((due.len(), &due[0].order), (1, &order()));
    assert_eq!((service.activity(&account(1)).len(), service.hurry(&job("job_2"))), (1, false));
}

/// It was paid for: whoever asks about it, or wants it stopped, its row says that nothing of it is left, also after a
/// restart, until the user puts it aside. Nobody asks for it again by himself.
#[test]
fn a_task_the_cloud_does_not_know_any_more_stays_until_it_is_put_aside() {
    type Asks = fn(&CloudJobService, &CloudRequestPlanner<'_>, &CloudContext<'_>);
    let about = |tool| CloudToolCall { job: Some(job("job_1")), ..CloudToolCall::new(tool, Vec::new()) };
    let by: [(&str, Asks); 4] = [
        ("a look", |jobs, planner, ctx| drop(jobs.look(&jobs.runs(), planner, ctx))),
        ("the account's runs", |jobs, planner, ctx| drop(jobs.follow_account_runs(&account(1), planner, ctx))),
        ("a stop", |jobs, planner, ctx| drop(jobs.stop(&job("job_1"), planner, ctx))),
        ("a tool", |jobs, planner, ctx| {
            let about = CloudToolCall::new(FirstPartyCloudTool::Status, Vec::new());
            let about = CloudToolCall { job: Some(job("job_1")), ..about };
            drop(jobs.call(&about, Hearer::Engine, planner, ctx));
        }),
    ];
    for (who, asks_for_it) in by {
        let h = Harness::new(1);
        let service = CloudJobService::load(h.storage.as_ref()).unwrap();
        h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_1") }));
        let call = CloudToolCall {
            order: Some(order()),
            ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"research"}"#.to_vec())
        };
        asks(|planner| service.dispatch(&call, planner, &h.ctx())).unwrap();
        h.transport.answer(Err(MutationFailure::definite(CloudFailure::NotFound)));
        asks(|planner| asks_for_it(&service, planner, &h.ctx()));

        let again = CloudJobService::load(h.storage.as_ref()).unwrap();
        for service in [&service, &again] {
            let [shown] = service.activity(&account(1)).try_into().unwrap();
            let standing = (shown.phase, shown.delivery, shown.is_stopping, shown.may_put_aside());
            let gone = (RunPhase::Job(JobPhase::Failed), Some(Delivery::Gone), false, true);
            assert_eq!((standing, shown.allows_next_task()), (gone, true), "{who}");
            assert!(service.pollable(&account(1)).is_empty() && service.unwanted(&account(1)).is_empty(), "{who}");
            assert!(service.due(&account(1), h.clock.monotonic()).is_empty(), "{who}");
        }
        // The cloud has it after all: whoever asked for it heard so.
        h.transport.answer(Ok(CloudAnswer::Body(status("running", &Value::Null))));
        asks(|planner| again.call(&about(FirstPartyCloudTool::Status), Hearer::Engine, planner, &h.ctx())).unwrap();
        assert_eq!(again.pollable(&account(1)).len(), 1, "{who}");

        let row = service.runs().remove(0).request_id;
        assert_eq!(service.put_aside(&row, &account(1), h.storage.as_ref()), Ok(true), "{who}");
        assert!(CloudJobService::load(h.storage.as_ref()).unwrap().activity(&account(1)).is_empty(), "{who}");
    }
}

#[test]
fn a_failed_task_says_why_and_another_account_sees_none_of_it() {
    let h = Harness::new(1);
    let service = ended(&h, "failed", &json!({ "failure_code": "account_wallet_insufficient" }));
    let shown = &service.activity(&account(1))[0];
    assert_eq!(shown.failure.as_deref(), Some("account_wallet_insufficient"));
    assert_eq!(shown.phase, RunPhase::Job(JobPhase::Failed));
    assert!(service.activity(&account(2)).is_empty() && service.due(&account(2), h.clock.monotonic()).is_empty());
    // A text is no code.
    let service = ended(&Harness::new(1), "failed", &json!({ "failure_code": "It broke." }));
    assert_eq!(service.activity(&account(1))[0].failure, None);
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

#[test]
fn file_delivery_decisions_protect_user_edits_adopt_killed_writes_and_refuse_conflicts() {
    let h1 = Sha256Digest::hash_bytes(b"first");
    let h2 = Sha256Digest::hash_bytes(b"different");
    let planned = TrackedFile {
        id: String::from("art_1"),
        saved_path: String::from("artifacts/report.md"),
        sha256: Some(h1),
        size: Some(5),
        state: FileDeliveryState::Planned,
    };
    let delivered = TrackedFile { state: FileDeliveryState::Delivered, ..planned.clone() };

    assert_eq!(
        decide_file_delivery(
            Some(&delivered),
            Some(h1),
            &ObservedFile::RecordedIntact { saved_path: String::from("artifacts/report.md"), sha256: h1, bytes: 5 }
        ),
        FileDeliveryAction::AlreadyDelivered {
            saved_path: String::from("artifacts/report.md"),
            sha256: Some(h1),
            bytes: Some(5),
        }
    );
    assert_eq!(
        decide_file_delivery(
            Some(&delivered),
            Some(h1),
            &ObservedFile::RecordedModified { saved_path: String::from("artifacts/report.md") }
        ),
        FileDeliveryAction::KeepModified { saved_path: String::from("artifacts/report.md") }
    );
    // Kill after write, before artifacts.json commit: disk matches planned digest -> adopt without duplicating.
    assert_eq!(
        decide_file_delivery(
            Some(&planned),
            None,
            &ObservedFile::PlannedPresent {
                saved_path: String::from("artifacts/report.md"),
                actual_sha256: h1,
                bytes: 5,
            }
        ),
        FileDeliveryAction::AdoptLanded { saved_path: String::from("artifacts/report.md"), sha256: h1, bytes: 5 }
    );
    // Planned path occupied by different content -> save cloud version beside it under a free name.
    assert_eq!(
        decide_file_delivery(
            Some(&planned),
            Some(h1),
            &ObservedFile::PlannedPresent {
                saved_path: String::from("artifacts/report.md"),
                actual_sha256: h2,
                bytes: 9,
            }
        ),
        FileDeliveryAction::FetchAndPlace { planned_path: None }
    );
    // Unplanned + unannounced sha256 with a file already at natural path -> fetch & verify before adopting or saving beside.
    assert_eq!(
        decide_file_delivery(
            None,
            None,
            &ObservedFile::PlannedPresent {
                saved_path: String::from("artifacts/report.md"),
                actual_sha256: h2,
                bytes: 9,
            }
        ),
        FileDeliveryAction::FetchAndAdoptOrPlaceAside {
            planned_path: String::from("artifacts/report.md"),
            disk_sha256: h2,
            disk_bytes: 9,
        }
    );
    // Kill before file landed -> keep planned path and place once.
    assert_eq!(
        decide_file_delivery(
            Some(&planned),
            Some(h1),
            &ObservedFile::PlannedAbsent { saved_path: String::from("artifacts/report.md") }
        ),
        FileDeliveryAction::FetchAndPlace { planned_path: Some(String::from("artifacts/report.md")) }
    );
    // Already delivered and later deleted while retrying a sibling -> do not silently resurrect.
    assert_eq!(
        decide_file_delivery(
            Some(&delivered),
            Some(h1),
            &ObservedFile::RecordedMissing { saved_path: String::from("artifacts/report.md") }
        ),
        FileDeliveryAction::AlreadyDelivered {
            saved_path: String::from("artifacts/report.md"),
            sha256: Some(h1),
            bytes: Some(5),
        }
    );
    // Fresh retry (hurry) with missing disk file -> place back at recorded path via put_where_free.
    assert_eq!(
        decide_file_delivery(
            None,
            Some(h1),
            &ObservedFile::RecordedMissing { saved_path: String::from("artifacts/report.md") }
        ),
        FileDeliveryAction::FetchAndPlace { planned_path: Some(String::from("artifacts/report.md")) }
    );
    assert_eq!(
        decide_file_delivery(None, Some(h1), &ObservedFile::Absent),
        FileDeliveryAction::FetchAndPlace { planned_path: None }
    );
    assert_eq!(
        decide_file_delivery(None, Some(h1), &ObservedFile::Occupied { saved_path: String::from("artifacts/x") }),
        FileDeliveryAction::FetchAndPlace { planned_path: None }
    );
    assert_eq!(
        decide_file_delivery(
            None,
            Some(h1),
            &ObservedFile::ReadFailed {
                saved_path: String::from("artifacts/x"),
                failure: DiskFailure::PermissionDenied,
            }
        ),
        FileDeliveryAction::ReadFailed { failure: DiskFailure::PermissionDenied }
    );
}

#[test]
fn planned_file_delivery_survives_restart_rolls_back_on_storage_failure_and_freezes_on_account_change() {
    let h = Harness::new(1);
    let service = ended(&h, "completed", &Value::Null);
    let digest = Sha256Digest::hash_bytes(b"report");
    let plan = TrackedFile {
        id: String::from("art_1"),
        saved_path: String::from("artifacts/report.md"),
        sha256: Some(digest),
        size: Some(6),
        state: FileDeliveryState::Planned,
    };

    let job_id = job("job_1");
    let tracked = |jobs, ep| DeliveryOrder::Tracked {
        jobs,
        job: &job_id,
        origin_epoch: epoch(ep),
        account: h.account.as_ref(),
        storage: h.storage.as_ref(),
    };

    // Storage failure before disk write rolls back the in-memory plan.
    h.storage.fail_next_write(MutationFailure::definite(StorageFailure::StorageFull));
    assert_eq!(tracked(&service, 1).record_plan(plan.clone()), Err(DomainError::Storage(StorageFailure::StorageFull)));
    assert_eq!(tracked(&service, 1).plan("art_1").unwrap(), (None, Vec::new()));

    // Durable plan survives process kill + reload.
    let saved_plan = tracked(&service, 1).record_plan(plan.clone()).unwrap();
    assert_eq!(saved_plan, plan);
    let reloaded = CloudJobService::load(h.storage.as_ref()).unwrap();
    assert_eq!(tracked(&reloaded, 1).plan("art_1").unwrap(), (Some(plan.clone()), Vec::new()));

    // Account switches to acct_2: planning, marking delivered, and settling are all frozen with StaleEpoch.
    h.account.switch_to(2);
    assert_eq!(tracked(&reloaded, 1).authorize(), Err(DomainError::StaleEpoch));
    assert_eq!(tracked(&reloaded, 1).record_plan(plan.clone()), Err(DomainError::StaleEpoch));
    assert_eq!(tracked(&reloaded, 1).mark_delivered(plan.clone()), Err(DomainError::StaleEpoch));
    assert_eq!(
        reloaded.attempted(
            &job("job_1"),
            epoch(1),
            Attempt::Saved,
            h.clock.monotonic(),
            h.account.as_ref(),
            h.storage.as_ref(),
        ),
        Err(DomainError::StaleEpoch)
    );

    // Even when acct_1 signs back in under a newer epoch (3), epoch 1's in-flight attempt is still frozen
    // and job_1 remains immediately due with zero backoff penalty for epoch 3.
    h.account.becomes(3, Some(account(1)));
    assert_eq!(
        reloaded.attempted(
            &job("job_1"),
            epoch(1),
            Attempt::Saved,
            h.clock.monotonic(),
            h.account.as_ref(),
            h.storage.as_ref(),
        ),
        Err(DomainError::StaleEpoch)
    );
    assert_eq!(reloaded.due(&account(1), h.clock.monotonic()).len(), 1);
    tracked(&reloaded, 3).mark_delivered(plan).unwrap();
    reloaded
        .attempted(&job("job_1"), epoch(3), Attempt::Saved, h.clock.monotonic(), h.account.as_ref(), h.storage.as_ref())
        .unwrap();
    assert!(reloaded.due(&account(1), h.clock.monotonic()).is_empty());

    assert_eq!(Attempt::of_error(&DomainError::StaleEpoch), Attempt::Frozen);
    assert_eq!(Attempt::of_error(&DomainError::Refused(CloudFailure::NotFound)), Attempt::Failed);
    assert_eq!(Attempt::of_error(&DomainError::ContractIncompatible), Attempt::Failed);
    assert_eq!(Attempt::of_error(&DomainError::Unreachable), Attempt::Unanswered);
    assert_eq!(Attempt::of_error(&DomainError::Refused(CloudFailure::RateLimited)), Attempt::Unanswered);
}

type BeforePlace = Box<dyn FnMut(&str)>;

/// In-memory `RunFolderPort` that verifies step ordering (plan persisted BEFORE disk write,
/// account switches mid-fetch/pre-write, kill adoption, user edit preservation, and conflicts).
#[derive(Default)]
struct FakeFolder {
    disk: std::collections::BTreeMap<String, Vec<u8>>,
    manifest: std::collections::BTreeMap<String, (String, Sha256Digest, u64)>,
    marked_modified: Vec<String>,
    events: Vec<String>,
    /// The steps for whoever does not hold the folder itself.
    told: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    fail_occupied_once: bool,
    adopt_override: Option<FolderStep<String>>,
    write_failure: Option<DiskFailure>,
    on_before_place: Option<BeforePlace>,
}

impl FakeFolder {
    fn full(saved_path: &str) -> String {
        format!(".codepuppy/runs/job_1/{saved_path}")
    }
}

impl RunFolderPort for FakeFolder {
    fn full_path(&self, saved_path: &str) -> String {
        Self::full(saved_path)
    }

    fn inspect(&self, id: &str, planned_path: Option<&str>) -> ObservedFile {
        if let Some((saved_path, recorded_sha, recorded_len)) = self.manifest.get(id) {
            return match self.disk.get(saved_path) {
                None => ObservedFile::RecordedMissing { saved_path: saved_path.clone() },
                Some(bytes) => {
                    let sha = Sha256Digest::hash_bytes(bytes);
                    if sha == *recorded_sha && bytes.len() as u64 == *recorded_len {
                        ObservedFile::RecordedIntact {
                            saved_path: saved_path.clone(),
                            sha256: sha,
                            bytes: *recorded_len,
                        }
                    } else {
                        ObservedFile::RecordedModified { saved_path: saved_path.clone() }
                    }
                }
            };
        }
        if let Some(saved_path) = planned_path {
            if self.manifest.iter().any(|(other_id, (path, _, _))| other_id != id && path == saved_path) {
                return ObservedFile::Occupied { saved_path: saved_path.to_owned() };
            }
            return match self.disk.get(saved_path) {
                None => ObservedFile::PlannedAbsent { saved_path: saved_path.to_owned() },
                Some(bytes) => ObservedFile::PlannedPresent {
                    saved_path: saved_path.to_owned(),
                    actual_sha256: Sha256Digest::hash_bytes(bytes),
                    bytes: bytes.len() as u64,
                },
            };
        }
        ObservedFile::Absent
    }

    fn unplanned(
        &self,
        id: &str,
        name: &str,
        reserved: &[String],
    ) -> Result<Vec<(String, Sha256Digest, u64)>, DiskFailure> {
        let mut out = Vec::new();
        for (path, bytes) in &self.disk {
            let Some(entry) = path.strip_prefix("artifacts/") else { continue };
            let rank = if entry.eq_ignore_ascii_case(name) {
                Some(0usize)
            } else if let Some(rest) = entry.to_lowercase().strip_prefix(&format!("{}-", id.to_lowercase())) {
                if rest == name.to_lowercase() {
                    Some(1)
                } else {
                    rest.strip_suffix(&format!("-{}", name.to_lowercase()))
                        .and_then(|n| n.parse::<usize>().ok())
                        .filter(|&k| k >= 2)
                }
            } else {
                None
            };
            let Some(rank) = rank else { continue };
            let owned_other = self.manifest.iter().any(|(oid, (p, _, _))| oid != id && p == path);
            if owned_other || reserved.iter().any(|r| r.eq_ignore_ascii_case(path)) {
                continue;
            }
            out.push((rank, path.clone(), Sha256Digest::hash_bytes(bytes), bytes.len() as u64));
        }
        out.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        Ok(out.into_iter().map(|(_, p, sha, len)| (p, sha, len)).collect())
    }

    fn choose_free_path(&self, id: &str, name: &str, reserved: &[String]) -> Result<String, DiskFailure> {
        let candidate = format!("artifacts/{name}");
        if !self.disk.contains_key(&candidate) && !reserved.contains(&candidate) {
            return Ok(candidate);
        }
        let mut attempt = 1usize;
        loop {
            let suffix = if attempt == 1 { String::new() } else { format!("{attempt}-") };
            let next = format!("artifacts/{id}-{suffix}{name}");
            if !self.disk.contains_key(&next) && !reserved.contains(&next) {
                return Ok(next);
            }
            attempt += 1;
        }
    }

    fn place_new(
        &mut self,
        saved_path: &str,
        spec: FileSpec<'_>,
        bytes: &[u8],
        may_publish: &dyn Fn() -> bool,
    ) -> FolderStep<String> {
        if let Some(hook) = self.on_before_place.as_mut() {
            hook(saved_path);
        }
        if !may_publish() {
            return FolderStep::Frozen;
        }
        self.told.borrow_mut().push(saved_path.to_owned());
        self.events.push(format!("place:{saved_path}"));
        if let Some(failure) = self.write_failure {
            return FolderStep::Io(LocalIoFailure::Write(failure));
        }
        if self.fail_occupied_once {
            self.fail_occupied_once = false;
            return FolderStep::Conflict;
        }
        if self.disk.contains_key(saved_path) {
            return FolderStep::Conflict;
        }
        let sha = Sha256Digest::hash_bytes(bytes);
        self.disk.insert(saved_path.to_owned(), bytes.to_vec());
        self.manifest.insert(spec.id.to_owned(), (saved_path.to_owned(), sha, bytes.len() as u64));
        FolderStep::Done(Self::full(saved_path))
    }

    fn adopt(
        &mut self,
        saved_path: &str,
        spec: FileSpec<'_>,
        (expected_sha256, expected_bytes): (Sha256Digest, u64),
        may_publish: &dyn Fn() -> bool,
    ) -> FolderStep<String> {
        if !may_publish() {
            return FolderStep::Frozen;
        }
        self.events.push(format!("adopt:{saved_path}"));
        if let Some(result) = self.adopt_override.take() {
            return result;
        }
        let Some(bytes) = self.disk.get(saved_path) else {
            return FolderStep::Conflict;
        };
        if bytes.len() as u64 != expected_bytes || Sha256Digest::hash_bytes(bytes) != expected_sha256 {
            return FolderStep::Conflict;
        }
        if let Some(failure) = self.write_failure {
            return FolderStep::Io(LocalIoFailure::Write(failure));
        }
        self.manifest.insert(spec.id.to_owned(), (saved_path.to_owned(), expected_sha256, expected_bytes));
        FolderStep::Done(Self::full(saved_path))
    }

    fn mark_modified(&mut self, id: &str, may_publish: &dyn Fn() -> bool) -> FolderStep<Option<String>> {
        if !may_publish() {
            return FolderStep::Frozen;
        }
        self.events.push(format!("modified:{id}"));
        if let Some(failure) = self.write_failure {
            return FolderStep::Io(LocalIoFailure::Write(failure));
        }
        self.marked_modified.push(id.to_owned());
        FolderStep::Done(self.manifest.get(id).map(|(path, _, _)| Self::full(path)))
    }

    fn keep_status(&mut self, said: &Value, may_publish: &dyn Fn() -> bool) -> FolderStep {
        if !may_publish() {
            return FolderStep::Frozen;
        }
        self.told.borrow_mut().push(format!("status {}", said["status"]));
        FolderStep::Done(())
    }

    fn close(&mut self, may_publish: &dyn Fn() -> bool) -> FolderStep {
        if !may_publish() {
            return FolderStep::Frozen;
        }
        match self.write_failure {
            Some(failure) => FolderStep::Io(LocalIoFailure::Write(failure)),
            None => FolderStep::Done(()),
        }
    }
}

#[test]
fn deliver_file_orders_plan_before_write_adopts_after_kill_keeps_edits_freezes_on_switch_and_surfaces_conflict() {
    let h = Harness::new(1);
    let service = ended(&h, "completed", &Value::Null);
    let job_id = job("job_1");
    let desc = json!({ "id": "art_1", "name": "report.md" });
    let spec = FileSpec { id: "art_1", name: "report.md", descriptor: &desc };
    let order = DeliveryOrder::Tracked {
        jobs: &service,
        job: &job_id,
        origin_epoch: epoch(1),
        account: h.account.as_ref(),
        storage: h.storage.as_ref(),
    };

    // 1. Plan is persisted in storage BEFORE place_new executes.
    let storage_seen_at_place = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let storage_c = std::sync::Arc::clone(&h.storage);
    let seen_c = std::sync::Arc::clone(&storage_seen_at_place);
    let mut folder = FakeFolder {
        on_before_place: Some(Box::new(move |_| {
            *seen_c.lock().unwrap() = storage_c.text(CloudStateFile::PendingRuns);
        })),
        ..FakeFolder::default()
    };
    let fetches = std::cell::Cell::new(0usize);
    let read = || {
        fetches.set(fetches.get() + 1);
        Ok(b"hello".to_vec())
    };
    let step = deliver_file(
        &order,
        &mut folder,
        spec,
        FileBytes::Fetch { announced_sha256: Some(Sha256Digest::hash_bytes(b"hello")), read: &read },
    );
    assert_eq!(step, FileStep::Done(String::from(".codepuppy/runs/job_1/artifacts/report.md")));
    assert_eq!(fetches.get(), 1);
    assert!(
        storage_seen_at_place.lock().unwrap().contains("\"state\": \"planned\""),
        "plan must be durably persisted in PendingRuns BEFORE writing the artifact file"
    );
    assert!(h.storage.text(CloudStateFile::PendingRuns).contains("\"state\": \"delivered\""));

    // 2. User edits report.md -> retry keeps user edits, marks modified, 0 extra fetches, 0 overwrites.
    folder.disk.insert(String::from("artifacts/report.md"), b"user edited".to_vec());
    folder.events.clear();
    let step = deliver_file(
        &order,
        &mut folder,
        spec,
        FileBytes::Fetch { announced_sha256: Some(Sha256Digest::hash_bytes(b"hello")), read: &read },
    );
    assert_eq!(step, FileStep::Done(String::from(".codepuppy/runs/job_1/artifacts/report.md")));
    assert_eq!(fetches.get(), 1, "already-delivered modified file must not be re-fetched");
    assert_eq!(folder.disk["artifacts/report.md"], b"user edited");
    assert_eq!(folder.events, ["modified:art_1"]);

    // 3. Kill after write before manifest commit -> restart adopts landed file without writing or fetching.
    let h_kill = Harness::new(1);
    let svc_kill = ended(&h_kill, "completed", &Value::Null);
    let bytes = b"landed";
    let sha = Sha256Digest::hash_bytes(bytes);
    DeliveryOrder::Tracked {
        jobs: &svc_kill,
        job: &job_id,
        origin_epoch: epoch(1),
        account: h_kill.account.as_ref(),
        storage: h_kill.storage.as_ref(),
    }
    .record_plan(TrackedFile {
        id: String::from("art_1"),
        saved_path: String::from("artifacts/report.md"),
        sha256: Some(sha),
        size: Some(bytes.len() as u64),
        state: FileDeliveryState::Planned,
    })
    .unwrap();
    let reloaded = CloudJobService::load(h_kill.storage.as_ref()).unwrap();
    let mut kill_folder = FakeFolder::default();
    kill_folder.disk.insert(String::from("artifacts/report.md"), bytes.to_vec());
    let kill_order = DeliveryOrder::Tracked {
        jobs: &reloaded,
        job: &job_id,
        origin_epoch: epoch(1),
        account: h_kill.account.as_ref(),
        storage: h_kill.storage.as_ref(),
    };
    let kill_fetches = std::cell::Cell::new(0usize);
    let read_kill = || {
        kill_fetches.set(kill_fetches.get() + 1);
        Ok(bytes.to_vec())
    };
    let adopted = deliver_file(
        &kill_order,
        &mut kill_folder,
        spec,
        FileBytes::Fetch { announced_sha256: Some(sha), read: &read_kill },
    );
    assert_eq!(adopted, FileStep::Done(String::from(".codepuppy/runs/job_1/artifacts/report.md")));
    assert_eq!(
        (kill_fetches.get(), kill_folder.disk.len(), kill_folder.events.as_slice()),
        (0, 1, &["adopt:artifacts/report.md".to_owned()][..])
    );

    // 4. Other content at planned path -> leaves existing file alone, saves cloud version beside it
    // under a free name, updates plan before writing, and delivers cleanly.
    let mut aside_folder = FakeFolder::default();
    aside_folder.disk.insert(String::from("artifacts/report.md"), b"someone else".to_vec());
    let h_aside = Harness::new(1);
    let svc_aside = ended(&h_aside, "completed", &Value::Null);
    let aside_order = DeliveryOrder::Tracked {
        jobs: &svc_aside,
        job: &job_id,
        origin_epoch: epoch(1),
        account: h_aside.account.as_ref(),
        storage: h_aside.storage.as_ref(),
    };
    aside_order
        .record_plan(TrackedFile {
            id: String::from("art_1"),
            saved_path: String::from("artifacts/report.md"),
            sha256: Some(sha),
            size: Some(bytes.len() as u64),
            state: FileDeliveryState::Planned,
        })
        .unwrap();
    let step = deliver_file(&aside_order, &mut aside_folder, spec, FileBytes::Inline(bytes));
    assert_eq!(step, FileStep::Done(String::from(".codepuppy/runs/job_1/artifacts/art_1-report.md")));
    assert_eq!(aside_folder.disk["artifacts/report.md"], b"someone else");
    assert_eq!(aside_folder.disk["artifacts/art_1-report.md"], bytes);

    // 5. Account switches mid-fetch even when read returns Ok(bytes) -> freezes BEFORE place_new!
    let h_sw = Harness::new(1);
    let svc_sw = ended(&h_sw, "completed", &Value::Null);
    let sw_order = DeliveryOrder::Tracked {
        jobs: &svc_sw,
        job: &job_id,
        origin_epoch: epoch(1),
        account: h_sw.account.as_ref(),
        storage: h_sw.storage.as_ref(),
    };
    let mut sw_folder = FakeFolder::default();
    let acct_sw = std::sync::Arc::clone(&h_sw.account);
    let read_switch = || {
        acct_sw.switch_to(2);
        Ok(b"old account bytes".to_vec())
    };
    let step =
        deliver_file(&sw_order, &mut sw_folder, spec, FileBytes::Fetch { announced_sha256: None, read: &read_switch });
    assert_eq!(step, FileStep::Frozen);
    assert!(sw_folder.disk.is_empty() && sw_folder.events.is_empty(), "must never write after account switch");

    // 6. Concurrent creator takes target path right before put_where_free -> retries next free name and succeeds.
    let h_race = Harness::new(1);
    let svc_race = ended(&h_race, "completed", &Value::Null);
    let race_order = DeliveryOrder::Tracked {
        jobs: &svc_race,
        job: &job_id,
        origin_epoch: epoch(1),
        account: h_race.account.as_ref(),
        storage: h_race.storage.as_ref(),
    };
    let mut race_folder = FakeFolder { fail_occupied_once: true, ..FakeFolder::default() };
    let step = deliver_file(&race_order, &mut race_folder, spec, FileBytes::Inline(b"cloud"));
    assert_eq!(step, FileStep::Done(String::from(".codepuppy/runs/job_1/artifacts/art_1-report.md")));
    assert_eq!(race_folder.events, ["place:artifacts/report.md", "place:artifacts/art_1-report.md"]);

    // 7. Three distinct adopt outcomes (OtherContent vs ReadFailed vs WriteFailed) + domain retry & hurry.
    let h_io = Harness::new(1);
    let svc_io = ended(&h_io, "completed", &Value::Null);
    let io_order = DeliveryOrder::Tracked {
        jobs: &svc_io,
        job: &job_id,
        origin_epoch: epoch(1),
        account: h_io.account.as_ref(),
        storage: h_io.storage.as_ref(),
    };
    let mut read_err_folder = FakeFolder {
        adopt_override: Some(FolderStep::Io(LocalIoFailure::Read(DiskFailure::PermissionDenied))),
        ..FakeFolder::default()
    };
    read_err_folder.disk.insert(String::from("artifacts/report.md"), bytes.to_vec());
    assert_eq!(
        deliver_file(&io_order, &mut read_err_folder, spec, FileBytes::Inline(bytes)),
        FileStep::IoFailed(LocalIoFailure::Read(DiskFailure::PermissionDenied))
    );
    let mut write_err_folder = FakeFolder {
        adopt_override: Some(FolderStep::Io(LocalIoFailure::Write(DiskFailure::NoSpace))),
        ..FakeFolder::default()
    };
    write_err_folder.disk.insert(String::from("artifacts/report.md"), bytes.to_vec());
    assert_eq!(
        deliver_file(&io_order, &mut write_err_folder, spec, FileBytes::Inline(bytes)),
        FileStep::IoFailed(LocalIoFailure::Write(DiskFailure::NoSpace))
    );
    svc_io
        .attempted(
            &job_id,
            epoch(1),
            Attempt::LocalFailed(LocalIoFailure::Write(DiskFailure::NoSpace)),
            h_io.clock.monotonic(),
            h_io.account.as_ref(),
            h_io.storage.as_ref(),
        )
        .unwrap();
    assert_eq!(
        svc_io.activity(&account(1))[0].delivery,
        Some(Delivery::LocalBlocked(LocalIoFailure::Write(DiskFailure::NoSpace)))
    );
    assert!(svc_io.due(&account(1), h_io.clock.monotonic()).is_empty(), "waits for domain retry pause");
    assert!(svc_io.hurry(&job_id), "hurry clears local-failure pause immediately");
    assert_eq!(svc_io.due(&account(1), h_io.clock.monotonic()).len(), 1);
    assert_eq!(svc_io.activity(&account(1))[0].delivery, Some(Delivery::Fetching));
}

#[test]
fn automation_crash_before_manifest_commit_adopts_natural_path_without_duplicating() {
    let h = Harness::new(1);
    let order = DeliveryOrder::Account { origin_epoch: epoch(1), account: h.account.as_ref() };
    let answer_bytes = b"Three things.";
    let report_bytes = b"report bytes";
    let report_sha = Sha256Digest::hash_bytes(report_bytes);
    let mut folder = FakeFolder::default();
    folder.disk.insert(String::from("artifacts/answer.md"), answer_bytes.to_vec());
    folder.disk.insert(String::from("artifacts/report.md"), report_bytes.to_vec());

    let answer_path = deliver_answer(&order, &mut folder, Some("Three things."));
    assert_eq!(
        answer_path.as_deref(),
        Some(".codepuppy/runs/job_1/artifacts/answer.md"),
        "crashed answer.md with matching content must be adopted, not saved as answer-answer.md"
    );

    let desc = json!({ "id": "art_1", "name": "report.md", "sha256": report_sha.to_hex() });
    let spec = FileSpec { id: "art_1", name: "report.md", descriptor: &desc };
    let fetches = std::cell::Cell::new(0usize);
    let read = || {
        fetches.set(fetches.get() + 1);
        Ok(report_bytes.to_vec())
    };
    let step =
        deliver_file(&order, &mut folder, spec, FileBytes::Fetch { announced_sha256: Some(report_sha), read: &read });
    assert_eq!(step, FileStep::Done(String::from(".codepuppy/runs/job_1/artifacts/report.md")));
    assert_eq!(fetches.get(), 0, "matching crashed file must be adopted without re-downloading");
    assert_eq!(
        folder.disk.keys().cloned().collect::<Vec<_>>(),
        ["artifacts/answer.md", "artifacts/report.md"],
        "automation crash recovery must never duplicate answer or artifact files"
    );

    // Account switch freezes deliver_answer as well.
    h.account.switch_to(2);
    let mut other_folder = FakeFolder::default();
    assert_eq!(deliver_answer(&order, &mut other_folder, Some("secret")), None);
    assert!(other_folder.disk.is_empty());
}

#[test]
fn user_changed_planned_file_before_restart_keeps_user_file_and_saves_cloud_version_beside_it() {
    let h = Harness::new(1);
    let service = ended(&h, "completed", &Value::Null);
    let job_id = job("job_1");
    let report_bytes = b"cloud report";
    let report_sha = Sha256Digest::hash_bytes(report_bytes);
    let order = DeliveryOrder::Tracked {
        jobs: &service,
        job: &job_id,
        origin_epoch: epoch(1),
        account: h.account.as_ref(),
        storage: h.storage.as_ref(),
    };
    order
        .record_plan(TrackedFile {
            id: String::from("art_report"),
            saved_path: String::from("artifacts/report.md"),
            sha256: Some(report_sha),
            size: Some(report_bytes.len() as u64),
            state: FileDeliveryState::Planned,
        })
        .unwrap();

    let mut folder = FakeFolder::default();
    folder.disk.insert(String::from("artifacts/report.md"), b"user edited before restart".to_vec());
    let desc = json!({
        "schemaVersion": 1, "id": "art_report", "source": "cloud", "name": "report.md",
        "size": report_bytes.len(), "sha256": report_sha.to_hex(),
        "contentRef": { "kind": "http-stream", "auth": "bearer", "url": "/v1/cloud/artifacts/art_report/content" }
    });
    let listed = vec![crate::delivery::MadeFile {
        name: String::from("report.md"),
        descriptor: desc.clone(),
        artifact: crate::ArtifactRef::decode(&desc),
    }];
    let done = crate::delivery::deliver_run_files(&order, &mut folder, Some("Three things."), &listed, &|_| {
        Ok(report_bytes.to_vec())
    });
    assert_eq!(done.attempt, Attempt::Saved, "task must succeed by saving cloud version beside user file");
    assert_eq!(folder.disk["artifacts/report.md"], b"user edited before restart");
    assert_eq!(folder.disk["artifacts/art_report-report.md"], report_bytes);
    assert_eq!(
        done.paths,
        [".codepuppy/runs/job_1/artifacts/answer.md", ".codepuppy/runs/job_1/artifacts/art_report-report.md"]
    );
}

#[test]
fn automation_two_same_named_products_killed_after_second_claims_aside_name_without_third_copy() {
    let h = Harness::new(1);
    let order = DeliveryOrder::Account { origin_epoch: epoch(1), account: h.account.as_ref() };
    let b1 = b"first report";
    let b2 = b"second report";
    let s1 = Sha256Digest::hash_bytes(b1);
    let s2 = Sha256Digest::hash_bytes(b2);

    let mut folder = FakeFolder::default();
    // art_1 committed to manifest at report.md; art_2 landed at art_2-report.md right before kill.
    folder.disk.insert(String::from("artifacts/report.md"), b1.to_vec());
    folder.manifest.insert(String::from("art_1"), (String::from("artifacts/report.md"), s1, b1.len() as u64));
    folder.disk.insert(String::from("artifacts/art_2-report.md"), b2.to_vec());

    let d1 = json!({
        "schemaVersion": 1, "id": "art_1", "source": "cloud", "name": "report.md", "size": b1.len(),
        "sha256": s1.to_hex(),
        "contentRef": { "kind": "http-stream", "auth": "bearer", "url": "/v1/cloud/artifacts/art_1/content" }
    });
    let d2 = json!({
        "schemaVersion": 1, "id": "art_2", "source": "cloud", "name": "report.md", "size": b2.len(),
        "sha256": s2.to_hex(),
        "contentRef": { "kind": "http-stream", "auth": "bearer", "url": "/v1/cloud/artifacts/art_2/content" }
    });
    let listed = vec![
        crate::delivery::MadeFile {
            name: String::from("report.md"),
            descriptor: d1.clone(),
            artifact: crate::ArtifactRef::decode(&d1),
        },
        crate::delivery::MadeFile {
            name: String::from("report.md"),
            descriptor: d2.clone(),
            artifact: crate::ArtifactRef::decode(&d2),
        },
    ];
    let done = crate::delivery::deliver_run_files(&order, &mut folder, None, &listed, &|art| match art.id() {
        "art_1" => Ok(b1.to_vec()),
        _ => Ok(b2.to_vec()),
    });
    assert_eq!(done.attempt, Attempt::Saved);
    assert_eq!(
        folder.disk.keys().cloned().collect::<Vec<_>>(),
        ["artifacts/art_2-report.md", "artifacts/report.md"],
        "second same-named automation file must be claimed at art_2-report.md, not written again as art_2-2-report.md"
    );
}

#[test]
fn delivered_path_replaced_by_directory_gets_new_plan_and_more_than_eight_collisions_still_succeed() {
    let h = Harness::new(1);
    let service = ended(&h, "completed", &Value::Null);
    let job_id = job("job_1");
    let bytes = b"cloud report";
    let sha = Sha256Digest::hash_bytes(bytes);

    // Attempt 1 delivered art_report at artifacts/report.md.
    DeliveryOrder::Tracked {
        jobs: &service,
        job: &job_id,
        origin_epoch: epoch(1),
        account: h.account.as_ref(),
        storage: h.storage.as_ref(),
    }
    .mark_delivered(TrackedFile {
        id: String::from("art_report"),
        saved_path: String::from("artifacts/report.md"),
        sha256: Some(sha),
        size: Some(bytes.len() as u64),
        state: FileDeliveryState::Delivered,
    })
    .unwrap();

    // User replaced artifacts/report.md with a directory (reported as Occupied), AND 10 sequential names
    // are already occupied on disk (proving no arbitrary 8-try cap turns collisions into DiskFailure).
    struct DirectoryAtDeliveredAndTenTaken {
        inner: FakeFolder,
        races_left: usize,
    }
    impl RunFolderPort for DirectoryAtDeliveredAndTenTaken {
        fn full_path(&self, saved_path: &str) -> String {
            self.inner.full_path(saved_path)
        }
        fn inspect(&self, id: &str, planned_path: Option<&str>) -> ObservedFile {
            if id == "art_report" && planned_path == Some("artifacts/report.md") {
                return ObservedFile::Occupied { saved_path: String::from("artifacts/report.md") };
            }
            self.inner.inspect(id, planned_path)
        }
        fn unplanned(
            &self,
            id: &str,
            name: &str,
            reserved: &[String],
        ) -> Result<Vec<(String, Sha256Digest, u64)>, DiskFailure> {
            self.inner.unplanned(id, name, reserved)
        }
        fn choose_free_path(&self, id: &str, name: &str, reserved: &[String]) -> Result<String, DiskFailure> {
            let mut all_reserved = reserved.to_vec();
            all_reserved.push(String::from("artifacts/report.md"));
            self.inner.choose_free_path(id, name, &all_reserved)
        }
        fn place_new(
            &mut self,
            saved_path: &str,
            spec: FileSpec<'_>,
            bytes: &[u8],
            may_publish: &dyn Fn() -> bool,
        ) -> FolderStep<String> {
            if saved_path == "artifacts/report.md" {
                return FolderStep::Conflict;
            }
            if self.races_left > 0 {
                self.races_left -= 1;
                return FolderStep::Conflict;
            }
            self.inner.place_new(saved_path, spec, bytes, may_publish)
        }
        fn adopt(
            &mut self,
            saved_path: &str,
            spec: FileSpec<'_>,
            exp: (Sha256Digest, u64),
            may_publish: &dyn Fn() -> bool,
        ) -> FolderStep<String> {
            self.inner.adopt(saved_path, spec, exp, may_publish)
        }
        fn mark_modified(&mut self, id: &str, may_publish: &dyn Fn() -> bool) -> FolderStep<Option<String>> {
            self.inner.mark_modified(id, may_publish)
        }
        fn keep_status(&mut self, said: &Value, may_publish: &dyn Fn() -> bool) -> FolderStep {
            self.inner.keep_status(said, may_publish)
        }
        fn close(&mut self, may_publish: &dyn Fn() -> bool) -> FolderStep {
            self.inner.close(may_publish)
        }
    }

    let order = DeliveryOrder::Tracked {
        jobs: &service,
        job: &job_id,
        origin_epoch: epoch(1),
        account: h.account.as_ref(),
        storage: h.storage.as_ref(),
    };
    let desc = json!({ "id": "art_report", "name": "report.md", "sha256": sha.to_hex() });
    let spec = FileSpec { id: "art_report", name: "report.md", descriptor: &desc };
    let mut folder = DirectoryAtDeliveredAndTenTaken { inner: FakeFolder::default(), races_left: 10 };
    let step = deliver_file(&order, &mut folder, spec, FileBytes::Inline(bytes));
    assert_eq!(
        step,
        FileStep::Done(String::from(".codepuppy/runs/job_1/artifacts/art_report-11-report.md")),
        "delivered path turned into directory must accept new plan and progress past >8 collisions"
    );
}

#[test]
fn a_due_run_is_fetched_in_order_and_nothing_goes_on_without_its_folder_or_its_account() {
    let asked = |h: &Harness| h.transport.sent_on(CloudRoute::JobStatus) + h.transport.sent_on(CloudRoute::JobFiles);
    let said = status("completed", &json!({ "finalAnswer": "done" }));
    let files = || Ok(CloudAnswer::Body(br#"{"artifacts":[]}"#.to_vec()));
    let due_of = |service: &CloudJobService, h: &Harness| service.due(&account(1), h.clock.monotonic()).pop();

    // Without its folder nothing is asked for, and the task says what it waits for.
    let h = Harness::new(1);
    let service = ended(&h, "completed", &Value::Null);
    let due = due_of(&service, &h).unwrap();
    let no_folder = || Err::<FakeFolder, _>(RunOpenError::Disk(DiskFailure::PermissionDenied));
    let blocked = LocalIoFailure::Read(DiskFailure::PermissionDenied);
    let came = asks(|planner| service.deliver_due(&due, epoch(1), no_folder, planner, &h.ctx()));
    assert_eq!((came, asked(&h)), (Attempt::LocalFailed(blocked), 0));
    assert_eq!(service.activity(&account(1))[0].delivery, Some(Delivery::LocalBlocked(blocked)));
    assert!(due_of(&service, &h).is_none(), "it is tried again in a moment");

    // What the cloud says of the end is kept first, then the files; then it is off the record.
    h.clock.advance_millis(1_000);
    h.transport.answer(Ok(CloudAnswer::Body(said.clone())));
    h.transport.answer(files());
    let folder = FakeFolder::default();
    let steps = std::rc::Rc::clone(&folder.told);
    let came = asks(|planner| service.deliver_due(&due, epoch(1), || Ok(folder), planner, &h.ctx()));
    assert_eq!((came, asked(&h)), (Attempt::Saved, 2));
    assert_eq!(*steps.borrow(), ["status \"completed\"", "artifacts/answer.md"]);
    assert_eq!(service.activity(&account(1))[0].delivery, Some(Delivery::Saved));

    // One that failed made nothing: what the cloud said is all there is.
    let h = Harness::new(1);
    let service = ended(&h, "failed", &Value::Null);
    let due = due_of(&service, &h).unwrap();
    h.transport.answer(Ok(CloudAnswer::Body(status("failed", &Value::Null))));
    let came = asks(|planner| service.deliver_due(&due, epoch(1), || Ok(FakeFolder::default()), planner, &h.ctx()));
    assert_eq!((came, h.transport.sent_on(CloudRoute::JobFiles)), (Attempt::Saved, 0));

    // The account leaves while its folder is opened, or while the cloud answers: nothing is asked for in the name of
    // the next one, and its own next sign-in finds the task due as if nobody had tried.
    for leaves_at_the_folder in [true, false] {
        let h = Harness::new(1);
        let service = ended(&h, "completed", &Value::Null);
        let due = due_of(&service, &h).unwrap();
        h.transport.answer(Ok(CloudAnswer::Body(said.clone())));
        let open = || {
            if leaves_at_the_folder {
                h.account.switch_to(2);
            } else {
                h.transport.switch_account_during_next_send();
            }
            Ok(FakeFolder::default())
        };
        let came = asks(|planner| service.deliver_due(&due, epoch(1), open, planner, &h.ctx()));
        assert_eq!((came, asked(&h)), (Attempt::Frozen, usize::from(!leaves_at_the_folder)));
        assert_eq!(due_of(&service, &h), Some(due));
    }
}

/// What the cloud says about another task is no answer about this one: nothing of it comes into this one's folder, and
/// this one stays due.
#[test]
fn what_is_said_of_another_task_is_neither_saved_nor_the_end_of_this_one() {
    let about = |id: &str, body: Vec<u8>| {
        let mut said: Value = serde_json::from_slice(&body).unwrap();
        said["job_id"] = json!(id);
        serde_json::to_vec(&said).unwrap()
    };
    let said = || status("completed", &json!({ "finalAnswer": "done" }));
    let listed = br#"{"artifacts":[{"name":"notes.md","id":"art_1"}]}"#.to_vec();
    for (status_of, files_of, kept) in
        [("job_2", "job_2", Vec::new()), ("job_1", "job_2", vec![String::from("status \"completed\"")])]
    {
        let h = Harness::new(1);
        let service = ended(&h, "completed", &Value::Null);
        let due = service.due(&account(1), h.clock.monotonic()).pop().unwrap();
        h.transport.answer(Ok(CloudAnswer::Body(about(status_of, said()))));
        h.transport.answer(Ok(CloudAnswer::Body(about(files_of, listed.clone()))));
        let folder = FakeFolder::default();
        let steps = std::rc::Rc::clone(&folder.told);
        let came = asks(|planner| service.deliver_due(&due, epoch(1), || Ok(folder), planner, &h.ctx()));
        assert_eq!((came, steps.borrow().clone()), (Attempt::Failed, kept), "{status_of} {files_of}");
        assert_eq!(service.activity(&account(1))[0].delivery, Some(Delivery::Failed));
        assert!(service.hurry(&job("job_1")), "it is still there to be fetched");
    }
}

#[test]
fn files_that_may_still_come_are_told_apart_from_those_that_will_not() {
    let blocked = Attempt::LocalFailed(LocalIoFailure::Write(DiskFailure::NoSpace));
    let told = |attempt| {
        let done = RunDelivery { paths: Vec::new(), missing: 0, attempt };
        (done.awaits(), done.is_local_blocked())
    };
    assert_eq!((told(Attempt::Unanswered), told(Attempt::Frozen)), ((true, false), (true, false)));
    assert_eq!(told(blocked), (true, true));
    assert_eq!((told(Attempt::Saved), told(Attempt::Failed)), ((false, false), (false, false)));
}
