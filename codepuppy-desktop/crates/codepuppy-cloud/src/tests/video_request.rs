//! A video question of an engine's tool call: started, followed and stopped by its request id, shared
//! by the calls that ask the same, and found again after a restart without paying twice.

use std::sync::mpsc;

use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Sha256Digest};
use codepuppy_contracts::storage::StorageFailure;

use super::activity::Held;
use super::{Harness, epoch, job};
use crate::activity::JobPhase;
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService, ReconcileFinding};
use crate::limits::CheckedLimits;
use crate::tools::{CloudRequestPlanner, CloudRoute, CloudToolCall, UploadConsentLedger};
use crate::video_archive::{SourceRange, VideoFailure, VideoState};
use crate::{CloudContext, CloudTransportPort, DomainError};

const CLIP: &[u8] = b"clip.mp4";

/// The question about the second minute of a video, whose cut is [`CLIP`].
fn question() -> CloudToolCall {
    CloudToolCall::video_question("what is said?", None)
        .with_cut(CLIP, SourceRange::new(60_000, 120_000).unwrap())
        .unwrap()
}

/// `VideoJobResultV1` of the contract sample for the asked range.
fn answer() -> String {
    r#"{"schema_version":1,"model":"gemini","model_revision":"r1","source_range":{"start_ms":60000,"end_ms":120000},
        "usage":{"input_tokens":7,"output_tokens":3},"response":{"kind":"inline","text":"hello"}}"#
        .to_owned()
}

fn status(id: &str, phase: &str, result: &str) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
    Ok(CloudAnswer::Body(
        format!(r#"{{"schema_version":1,"job_id":"{id}","status":"{phase}","result":{result},"error":null}}"#)
            .into_bytes(),
    ))
}

fn accepted(id: &str) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
    Ok(CloudAnswer::Accepted { job: job(id) })
}

fn lost() -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
    Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Timeout })
}

fn caller(name: &str) -> Sha256Digest {
    Sha256Digest::hash_bytes(name.as_bytes())
}

/// The cloud of one test and what its callers agreed to.
struct Asked {
    h: Harness,
    limits: CheckedLimits,
    consents: UploadConsentLedger,
}

impl Asked {
    fn new() -> Self {
        let mut consents = UploadConsentLedger::new();
        consents.grant(epoch(1), Sha256Digest::hash_bytes(CLIP));
        Self { h: Harness::new(1), limits: CheckedLimits::locked().unwrap(), consents }
    }

    fn planner(&self) -> CloudRequestPlanner<'_> {
        CloudRequestPlanner::new(&self.limits, &self.consents)
    }

    /// The runs as an application that starts now reads them.
    fn started(&self) -> CloudJobService {
        CloudJobService::load(self.h.storage.as_ref()).unwrap()
    }

    fn start(&self, jobs: &CloudJobService, by: &str) -> Result<crate::VideoStanding, DomainError> {
        jobs.start_video(caller(by), &question(), CLIP, &self.planner(), &self.h.ctx())
    }

    /// Asks later, when the job may be asked about again.
    fn follow(&self, jobs: &CloudJobService, by: &str, id: &crate::VideoStanding) -> Result<VideoState, DomainError> {
        self.h.clock.advance_millis(1_000);
        Ok(jobs.follow_video(caller(by), &id.request_id, &self.planner(), &self.h.ctx())?.state)
    }

    fn cancel(&self, jobs: &CloudJobService, by: &str, id: &crate::VideoStanding) -> Result<VideoState, DomainError> {
        Ok(jobs.cancel_video(caller(by), &id.request_id, &self.planner(), &self.h.ctx())?.state)
    }

    /// How many questions were paid for, how often a job was asked about, and how many were stopped.
    fn sent(&self) -> [usize; 3] {
        [CloudRoute::VideoUnderstand, CloudRoute::JobStatus, CloudRoute::JobCancel]
            .map(|route| self.h.transport.sent_on(route))
    }
}

fn running(id: &str, phase: Option<JobPhase>) -> VideoState {
    VideoState::Running { job: job(id), phase }
}

#[test]
fn a_question_is_found_by_its_request_id_after_a_restart_and_answered_without_paying_again() {
    let asked = Asked::new();
    asked.h.transport.answer(accepted("job_1"));
    let id = asked.start(&asked.started(), "a").unwrap();
    assert_eq!(id.state, running("job_1", None));
    let sent: serde_json::Value = serde_json::from_slice(asked.h.transport.sent(0).body()).unwrap();
    assert_eq!(sent["source_range"], serde_json::json!({ "start_ms": 60_000, "end_ms": 120_000 }));
    assert_eq!(sent["question"], "what is said?");

    // The application starts again while the job runs, and once more after it answered.
    let jobs = asked.started();
    asked.h.transport.answer(status("job_1", "running", "null"));
    assert_eq!(asked.follow(&jobs, "a", &id), Ok(running("job_1", Some(JobPhase::Running))));
    asked.h.transport.answer(lost());
    assert_eq!(asked.follow(&jobs, "a", &id), Ok(running("job_1", Some(JobPhase::Running))), "it goes on");
    asked.h.transport.answer(status("job_1", "completed", &answer()));
    let answered = asked.follow(&jobs, "a", &id).unwrap();
    let VideoState::Answered { transcript, range, job: by, cached } = &answered else { panic!("{answered:?}") };
    assert_eq!((transcript.text.as_str(), transcript.model.as_str()), ("hello", "gemini"));
    assert_eq!((*range, by, *cached), (SourceRange::new(60_000, 120_000).unwrap(), &job("job_1"), false));
    assert_eq!(asked.follow(&jobs, "a", &id).as_ref(), Ok(&answered));
    assert_eq!(asked.sent(), [1, 3, 0], "a known answer is not asked for");

    let jobs = asked.started();
    asked.h.transport.answer(status("job_1", "completed", &answer()));
    assert_eq!(asked.follow(&jobs, "a", &id).as_ref(), Ok(&answered));
    // The same part of the same video, asked by another call.
    let again = asked.start(&jobs, "b").unwrap();
    assert_eq!(again.request_id, id.request_id);
    assert!(matches!(again.state, VideoState::Answered { cached: true, .. }), "{:?}", again.state);
    assert_eq!(asked.sent(), [1, 4, 0]);
    assert!(!asked.h.storage.text(CloudStateFile::PendingRuns).contains("hello"), "no answer is written down");
}

#[test]
fn a_job_is_not_asked_about_more_than_once_a_second() {
    let asked = Asked::new();
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    let id = asked.start(&jobs, "a").unwrap();
    for (millis, sent) in [(0, 1), (999, 1), (1, 2)] {
        asked.h.clock.advance_millis(millis);
        asked.h.transport.answer(status("job_1", "running", "null"));
        jobs.follow_video(caller("a"), &id.request_id, &asked.planner(), &asked.h.ctx()).unwrap();
        assert_eq!(asked.sent(), [1, sent, 0]);
    }
}

#[test]
fn only_the_call_that_asked_and_only_under_its_account_hears_of_a_question() {
    let asked = Asked::new();
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    let id = asked.start(&jobs, "a").unwrap();
    assert_eq!(asked.follow(&jobs, "b", &id), Err(DomainError::UnknownRequest));
    assert_eq!(asked.cancel(&jobs, "b", &id), Err(DomainError::UnknownRequest));

    asked.h.account.switch_to(2);
    assert_eq!(asked.follow(&jobs, "a", &id), Err(DomainError::StaleEpoch));
    assert_eq!(asked.cancel(&jobs, "a", &id), Err(DomainError::StaleEpoch));
    assert!(jobs.unwanted(epoch(2)).is_empty() && jobs.unwanted(epoch(1)).is_empty());
    assert_eq!(asked.sent(), [1, 0, 0], "the job of account 1 is not touched with the token of account 2");
}

#[test]
fn an_account_that_changes_while_a_clip_is_uploaded_gets_neither_the_job_nor_the_answer() {
    let asked = Asked::new();
    asked.h.transport.switch_account_during_next_send();
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    assert_eq!(asked.start(&jobs, "a"), Err(DomainError::StaleEpoch));
    assert!(jobs.runs()[0].is_frozen() && jobs.runs()[0].job() == Some(&job("job_1")));

    // An answer of the first account is no answer for the second.
    let asked = Asked::new();
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    let id = asked.start(&jobs, "a").unwrap();
    asked.h.transport.answer(status("job_1", "completed", &answer()));
    asked.follow(&jobs, "a", &id).unwrap();
    asked.h.account.switch_to(2);
    assert_eq!(asked.follow(&jobs, "a", &id), Err(DomainError::UnknownRequest));
    assert_eq!(asked.start(&jobs, "a"), Err(DomainError::UploadConsentMissing));
}

#[test]
fn a_job_two_calls_wait_for_is_stopped_when_the_last_gives_up() {
    let asked = Asked::new();
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    let (a, b) = (asked.start(&jobs, "a").unwrap(), asked.start(&jobs, "b").unwrap());
    assert_eq!((&a.request_id, asked.sent()), (&b.request_id, [1, 0, 0]));

    assert_eq!(asked.cancel(&jobs, "a", &a), Ok(VideoState::Cancelled));
    assert_eq!(asked.sent(), [1, 0, 0], "the other one still waits");
    asked.h.transport.answer(status("job_1", "running", "null"));
    assert_eq!(asked.follow(&jobs, "b", &b), Ok(running("job_1", Some(JobPhase::Running))));
    assert_eq!(asked.follow(&jobs, "a", &a), Ok(VideoState::Cancelled));
    asked.h.transport.answer(status("job_1", "cancelling", "null"));
    assert_eq!(asked.cancel(&jobs, "b", &b), Ok(VideoState::Cancelled));
    assert_eq!((asked.sent(), jobs.unwanted(epoch(1))), ([1, 1, 1], Vec::new()));
}

#[test]
fn a_cancel_the_cloud_did_not_hear_is_kept_and_one_that_came_too_late_loses_no_answer() {
    let asked = Asked::new();
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    let id = asked.start(&jobs, "a").unwrap();
    asked.h.transport.answer(lost());
    asked.h.transport.answer(lost());
    assert_eq!(asked.cancel(&jobs, "a", &id), Ok(VideoState::Cancelled));
    assert_eq!(asked.sent(), [1, 1, 1], "its status is read back, and the cancel is not sent twice");
    let jobs = asked.started();
    assert_eq!(jobs.unwanted(epoch(1)), [job("job_1")], "also after a restart");

    // By then the job had an answer, which is paid for: whoever asks next gets it.
    asked.h.transport.answer(status("job_1", "completed", "null"));
    asked.h.transport.answer(status("job_1", "completed", &answer()));
    jobs.stop(&job("job_1"), &asked.planner(), &asked.h.ctx()).unwrap();
    assert!(jobs.runs().is_empty() && jobs.unwanted(epoch(1)).is_empty());
    assert_eq!(asked.follow(&jobs, "a", &id), Ok(VideoState::Cancelled));
    assert!(matches!(asked.start(&jobs, "b").unwrap().state, VideoState::Answered { cached: true, .. }));
    assert_eq!(asked.sent()[0], 1);
}

#[test]
fn a_question_whose_sending_was_not_answered_is_looked_up_and_only_sent_again_when_it_never_arrived() {
    let asked = Asked::new();
    let unreachable = || ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout };
    asked.h.transport.answer(lost());
    asked.h.transport.find(unreachable());
    let jobs = asked.started();
    let id = asked.start(&jobs, "a").unwrap();
    assert_eq!(id.state, VideoState::Unconfirmed);
    let jobs = asked.started();
    asked.h.transport.find(unreachable());
    assert_eq!(asked.follow(&jobs, "a", &id), Ok(VideoState::Unconfirmed));
    asked.h.transport.find(ReconcileFinding::NotReceived);
    assert_eq!(asked.follow(&jobs, "a", &id), Ok(VideoState::NotReceived));
    assert_eq!(asked.sent(), [1, 0, 0]);

    asked.h.transport.answer(accepted("job_1"));
    let resent = asked.start(&jobs, "a").unwrap();
    assert_eq!((&resent.request_id, resent.state), (&id.request_id, running("job_1", None)));
    let (first, second) = (asked.h.transport.sent(0), asked.h.transport.sent(1));
    assert_eq!(first, second, "the same request with the same idempotency key");
}

#[test]
fn a_call_that_asks_what_another_is_sending_joins_it() {
    let asked = Asked::new();
    let (entered, waits) = mpsc::sync_channel(1);
    let (release, released) = mpsc::channel();
    let held = Held::new(&asked.h.transport as &dyn CloudTransportPort, entered, released);
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    std::thread::scope(|scope| {
        let sending = scope.spawn(|| {
            let ctx = CloudContext { transport: &held, ..asked.h.ctx() };
            jobs.start_video(caller("a"), &question(), CLIP, &asked.planner(), &ctx).unwrap()
        });
        waits.recv().unwrap();
        let b = asked.start(&jobs, "b").unwrap();
        assert_eq!(b.state, VideoState::Sending);
        assert_eq!(asked.follow(&jobs, "b", &b), Ok(VideoState::Sending));
        release.send(()).unwrap();
        assert_eq!(sending.join().unwrap().request_id, b.request_id);
        assert_eq!(asked.sent(), [1, 0, 0]);
        // Whoever sent it may give up without taking the job from the other.
        assert_eq!(asked.cancel(&jobs, "a", &b), Ok(VideoState::Cancelled));
        assert_eq!(asked.sent(), [1, 0, 0]);
    });
}

#[test]
fn a_question_that_cannot_be_put_on_record_is_not_sent() {
    let asked = Asked::new();
    let jobs = asked.started();
    asked.h.storage.fail_next_write(MutationFailure::definite(StorageFailure::Interrupted));
    let refused = asked.start(&jobs, "a").unwrap_err();
    assert_eq!(refused, DomainError::Storage(StorageFailure::Interrupted));
    assert_eq!(VideoFailure::from(refused).code(), "unavailable");
    assert_eq!((asked.sent(), jobs.runs().len()), ([0, 0, 0], 0));
}

#[test]
fn a_job_that_fails_says_why_and_the_question_can_be_asked_anew() {
    let asked = Asked::new();
    let mut jobs = asked.started();
    for (phase, result, code) in [
        ("failed", r#"{"failure_code":"provider_timeout"}"#, "provider_timeout"),
        ("failed", "null", "cloud_failed"),
        ("cancelled", "null", "cancelled"),
    ] {
        asked.h.transport.answer(accepted("job_1"));
        let id = asked.start(&jobs, "a").unwrap();
        asked.h.transport.answer(status("job_1", phase, result));
        let failed = Ok(VideoState::Failed { code: code.to_owned() });
        assert_eq!(asked.follow(&jobs, "a", &id), failed);
        jobs = asked.started();
        assert_eq!(asked.follow(&jobs, "a", &id), failed, "also after a restart");
    }
    assert_eq!(asked.sent(), [3, 3, 0]);
}

#[test]
fn a_refused_question_is_not_kept_and_its_code_is_one_an_engine_reads() {
    let asked = Asked::new();
    let jobs = asked.started();
    let named = |code: &str| CloudFailure::InvalidRequest { code: Some(code.to_owned()) };
    for (refusal, code) in [
        (CloudFailure::Unauthorized, "unauthorized"),
        (CloudFailure::PaymentRequired, "payment-required"),
        (named("video_input_exceeds_upstream"), "video_input_exceeds_upstream"),
        (named("Not.A:Code"), "cloud_failed"),
        (CloudFailure::InvalidRequest { code: None }, "cloud_failed"),
    ] {
        asked.h.transport.answer(Err(MutationFailure::definite(refusal)));
        assert_eq!(VideoFailure::from(asked.start(&jobs, "a").unwrap_err()).code(), code);
        assert!(jobs.runs().is_empty());
    }
}
