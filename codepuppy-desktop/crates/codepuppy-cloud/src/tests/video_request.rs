//! A video question of an engine's tool call: started, followed and stopped by its request id, shared
//! by the calls that ask the same, and found again after a restart without paying twice.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};

use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Sha256Digest};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

use super::activity::Held;
use super::{Harness, account, epoch, job};
use crate::activity::JobPhase;
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService, ReconcileFinding};
use crate::limits::CheckedLimits;
use crate::tools::{CloudRequestPlanner, CloudRoute, CloudToolCall, UploadConsentLedger};
use crate::video_archive::{SourceRange, VideoAnswer, VideoAsk, VideoFailure, VideoState};
use crate::{AccountEpochPort, AccountNow, CloudContext, CloudStoragePorts, CloudTransportPort, DomainError};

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

/// The storage of a test where somebody looks at the runs each time they are written.
struct Looks<'a> {
    storage: &'a dyn CloudStoragePorts,
    look: &'a (dyn Fn() + Sync),
}

impl CloudStoragePorts for Looks<'_> {
    fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
        self.storage.read(file)
    }

    fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        (self.look)();
        self.storage.write(file, bytes)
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

/// Nothing of it is left in the cloud: the call that paid for it hears so and pays no second time, and whoever asks
/// anew is not held up by it.
#[test]
fn a_question_whose_job_the_cloud_does_not_know_is_over_for_its_call_and_may_be_asked_anew() {
    let asked = Asked::new();
    asked.h.transport.answer(accepted("job_1"));
    let id = asked.start(&asked.started(), "a").unwrap();
    let jobs = asked.started();
    asked.h.transport.answer(Err(MutationFailure::definite(CloudFailure::NotFound)));
    assert_eq!(asked.follow(&jobs, "a", &id), Err(DomainError::Refused(CloudFailure::NotFound)));
    let gone = VideoState::Failed { code: String::from("not-found") };
    for jobs in [&jobs, &asked.started()] {
        assert_eq!(asked.follow(jobs, "a", &id), Ok(gone.clone()));
        assert_eq!(asked.start(jobs, "a").unwrap().state, gone);
    }
    assert_eq!((asked.sent(), jobs.runs().len()), ([1, 1, 0], 1));

    asked.h.transport.answer(accepted("job_2"));
    assert_eq!(asked.start(&jobs, "b").unwrap().state, running("job_2", None));
    assert_eq!((asked.sent(), jobs.runs().len()), ([2, 1, 0], 2));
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
    assert!(jobs.unwanted(&account(2)).is_empty() && jobs.unwanted(&account(1)).is_empty());
    assert_eq!(asked.sent(), [1, 0, 0], "the job of account 1 is not touched with the token of account 2");
}

#[test]
fn an_account_that_changes_while_a_clip_is_uploaded_gets_neither_the_job_nor_the_answer() {
    let asked = Asked::new();
    asked.h.transport.switch_account_during_next_send();
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    assert_eq!(asked.start(&jobs, "a"), Err(DomainError::StaleEpoch));
    assert_eq!((&jobs.runs()[0].account, jobs.runs()[0].job()), (&account(1), Some(&job("job_1"))));

    // An answer of the first account is no answer for the second.
    let asked = Asked::new();
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    let id = asked.start(&jobs, "a").unwrap();
    asked.h.transport.answer(status("job_1", "completed", &answer()));
    asked.follow(&jobs, "a", &id).unwrap();
    asked.h.account.switch_to(2);
    assert_eq!(asked.follow(&jobs, "a", &id), Err(DomainError::StaleEpoch));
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
    assert_eq!((asked.sent(), jobs.unwanted(&account(1))), ([1, 1, 1], Vec::new()));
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
    assert_eq!(jobs.unwanted(&account(1)), [job("job_1")], "also after a restart");

    // By then the job had an answer, which is paid for: whoever asks next gets it.
    asked.h.transport.answer(status("job_1", "completed", "null"));
    asked.h.transport.answer(status("job_1", "completed", &answer()));
    jobs.stop(&job("job_1"), &asked.planner(), &asked.h.ctx()).unwrap();
    assert!(jobs.runs().is_empty() && jobs.unwanted(&account(1)).is_empty());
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
        assert_eq!(b.state, VideoState::Sending { clip: Sha256Digest::hash_bytes(CLIP) });
        assert_eq!(asked.follow(&jobs, "b", &b), Ok(b.state.clone()));
        release.send(()).unwrap();
        assert_eq!(sending.join().unwrap().request_id, b.request_id);
        assert_eq!(asked.sent(), [1, 0, 0]);
        // Whoever sent it may give up without taking the job from the other.
        assert_eq!(asked.cancel(&jobs, "a", &b), Ok(VideoState::Cancelled));
        assert_eq!(asked.sent(), [1, 0, 0]);
    });
}

/// The footage takes a while to get there. The call that asks is told meanwhile that it goes, by the id it finds the
/// question by afterwards: also where the cloud refused it or never had it, and nothing is on record of it any more.
#[test]
fn a_call_is_told_that_its_footage_goes_and_later_what_came_of_it() {
    let refused = || Err(MutationFailure::definite(CloudFailure::PaymentRequired { code: None }));
    let failed = |code: &str| VideoState::Failed { code: code.to_owned() };
    for (answer, came_to) in [
        (accepted("job_1"), running("job_1", Some(JobPhase::Running))),
        (refused(), failed("payment-required")),
        (lost(), VideoState::NotReceived),
    ] {
        let asked = Asked::new();
        let (entered, waits) = mpsc::sync_channel(1);
        let (release, released) = mpsc::channel();
        let held = Held::new(&asked.h.transport as &dyn CloudTransportPort, entered, released);
        let is_lost = answer == lost();
        asked.h.transport.answer(answer);
        if is_lost {
            asked.h.transport.find(ReconcileFinding::NotReceived);
        } else {
            asked.h.transport.answer(status("job_1", "running", "null"));
        }
        let jobs = asked.started();
        // Everybody asks whenever something about one that came to nothing is written down, so between its last steps.
        let known = Mutex::new(None);
        let between = Mutex::new(Vec::new());
        let looks = Looks {
            storage: asked.h.storage.as_ref(),
            look: &|| {
                let known = known.lock().unwrap().clone();
                let hears = |by, id| jobs.follow_video(caller(by), id, &asked.planner(), &asked.h.ctx());
                between.lock().unwrap().extend(known.iter().flat_map(|id| ["a", "c"].map(|by| hears(by, id))));
            },
        };
        std::thread::scope(|scope| {
            // Gone with this thread, so that a failure here holds the other one up no longer.
            let release = release;
            let sending = scope.spawn(|| {
                let ctx = CloudContext { transport: &held, storage: &looks, ..asked.h.ctx() };
                jobs.start_video(caller("a"), &question(), CLIP, &asked.planner(), &ctx)
            });
            waits.recv().unwrap();
            assert_eq!(jobs.video_on_its_way(caller("b")), None);
            asked.start(&jobs, "c").unwrap();
            let goes = jobs.video_on_its_way(caller("a")).unwrap();
            assert_eq!(goes.state, VideoState::Sending { clip: Sha256Digest::hash_bytes(CLIP) });
            assert_eq!(asked.follow(&jobs, "a", &goes), Ok(goes.state.clone()));
            let is_accepted = matches!(came_to, VideoState::Running { .. });
            *known.lock().unwrap() = (!is_accepted).then(|| goes.request_id.clone());
            release.send(()).unwrap();
            // One the cloud did not answer is looked up.
            release.send(()).ok();
            sending.join().unwrap().ok();
            assert_eq!(jobs.video_on_its_way(caller("a")), None);
            let between = std::mem::take(&mut *between.lock().unwrap());
            assert!(between.is_empty() == is_accepted && between.iter().all(Result::is_ok), "{between:?}");
            assert_eq!(asked.follow(&jobs, "a", &goes), Ok(came_to.clone()));
            assert_eq!(asked.follow(&jobs, "b", &goes), Err(DomainError::UnknownRequest));
            if came_to == failed("payment-required") {
                assert_eq!(asked.cancel(&jobs, "a", &goes), Ok(VideoState::Cancelled));
                assert_eq!(asked.follow(&jobs, "a", &goes), Err(DomainError::UnknownRequest));
            }
            asked.h.transport.answer(status("job_1", "running", "null"));
            assert_eq!(asked.follow(&jobs, "c", &goes), Ok(came_to.clone()), "who joined it hears the same");
            assert_eq!(asked.sent()[0], 1);
        });
    }
}

/// The user stops the turn while its footage goes. The job the cloud makes of it all the same is stopped as soon as it is
/// known, and not where another call waits for the same.
#[test]
fn a_call_that_gives_up_while_its_footage_goes_leaves_no_job_behind_that_nobody_wants() {
    for is_shared in [false, true] {
        let asked = Asked::new();
        let (entered, waits) = mpsc::sync_channel(1);
        let (release, released) = mpsc::channel();
        let held = Held::new(&asked.h.transport as &dyn CloudTransportPort, entered, released);
        asked.h.transport.answer(accepted("job_1"));
        asked.h.transport.answer(status("job_1", "cancelled", "null"));
        let jobs = asked.started();
        std::thread::scope(|scope| {
            // Gone with this thread, so that a failure here holds the other one up no longer.
            let release = release;
            let sending = scope.spawn(|| {
                let ctx = CloudContext { transport: &held, ..asked.h.ctx() };
                jobs.start_video(caller("a"), &question(), CLIP, &asked.planner(), &ctx)
            });
            waits.recv().unwrap();
            let goes = jobs.video_on_its_way(caller("a")).unwrap();
            if is_shared {
                asked.start(&jobs, "b").unwrap();
            }
            assert_eq!(asked.cancel(&jobs, "a", &goes), Ok(VideoState::Cancelled));
            assert_eq!((jobs.video_on_its_way(caller("a")), asked.sent()), (None, [0, 0, 0]));
            // The question goes on, and then the cancel.
            release.send(()).unwrap();
            release.send(()).ok();
            assert_eq!(sending.join().unwrap().unwrap().state, VideoState::Cancelled);
            assert_eq!(asked.follow(&jobs, "a", &goes), Ok(VideoState::Cancelled));
            assert_eq!((asked.sent(), jobs.unwanted(&account(1))), ([1, 0, usize::from(!is_shared)], Vec::new()));
        });
    }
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
        (CloudFailure::PaymentRequired { code: None }, "payment-required"),
        (named("video_input_exceeds_upstream"), "video_input_exceeds_upstream"),
        (named("Not.A:Code"), "cloud_failed"),
        (CloudFailure::InvalidRequest { code: None }, "cloud_failed"),
    ] {
        asked.h.transport.answer(Err(MutationFailure::definite(refusal)));
        assert_eq!(VideoFailure::from(asked.start(&jobs, "a").unwrap_err()).code(), code);
        assert!(jobs.runs().is_empty());
    }
}

/// The account of a call during which something else happens: when it is asked for the `nth` time.
struct Meanwhile<'a> {
    account: &'a dyn AccountEpochPort,
    nth: AtomicUsize,
    happens: &'a (dyn Fn() + Send + Sync),
}

impl AccountEpochPort for Meanwhile<'_> {
    fn current(&self) -> AccountNow {
        if self.nth.fetch_sub(1, Ordering::SeqCst) == 1 {
            (self.happens)();
        }
        self.account.current()
    }
}

/// Runs `call` with a [`Meanwhile`] in which another call asks [`question`] and gets the answer.
fn while_another_is_answered<T>(nth: usize, call: impl Fn(&Asked, &CloudJobService, &CloudContext<'_>) -> T) -> T {
    let asked = Asked::new();
    let jobs = asked.started();
    let answered = || {
        asked.h.transport.answer(accepted("job_1"));
        let id = asked.start(&jobs, "a").unwrap();
        asked.h.transport.answer(status("job_1", "completed", &answer()));
        assert!(matches!(asked.follow(&jobs, "a", &id), Ok(VideoState::Answered { .. })));
    };
    let account = Meanwhile { account: asked.h.account.as_ref(), nth: AtomicUsize::new(nth), happens: &answered };
    let said = call(&asked, &jobs, &CloudContext { account: &account, ..asked.h.ctx() });
    assert_eq!(asked.sent(), [1, 1, 0], "one question is paid for once, when asked at the read {nth} of the account");
    assert_eq!(jobs.runs(), []);
    said
}

#[test]
fn a_question_another_call_gets_the_answer_to_meanwhile_is_not_paid_for_twice() {
    // Wherever the whole question of the other call falls into this one, until it would be sent.
    for nth in 1..=3 {
        let b = while_another_is_answered(nth, |asked, jobs, ctx| {
            jobs.start_video(caller("b"), &question(), CLIP, &asked.planner(), ctx)
        });
        let Ok(crate::VideoStanding { state: VideoState::Answered { job: by, cached, .. }, .. }) = &b else {
            panic!("{nth}: {b:?}")
        };
        assert_eq!((by, *cached), (&job("job_1"), true));
    }
    // The application itself asks no differently.
    for nth in 1..=2 {
        let own =
            while_another_is_answered(nth, |asked, jobs, ctx| jobs.ask_video(&question(), CLIP, &asked.planner(), ctx));
        assert!(matches!(&own, Ok(VideoAnswer::Transcript(said)) if said.text == "hello"), "{nth}: {own:?}");
    }
}

#[test]
fn a_question_that_ended_meanwhile_is_followed_even_before_its_answer_is_in_memory() {
    let asked = Asked::new();
    let jobs = asked.started();
    let ended = || {
        asked.h.transport.answer(accepted("job_1"));
        asked.start(&jobs, "a").unwrap();
        jobs.settle_job(&job("job_1"), &asked.h.ctx()).unwrap();
    };
    let account = Meanwhile { account: asked.h.account.as_ref(), nth: AtomicUsize::new(2), happens: &ended };
    let ctx = CloudContext { account: &account, ..asked.h.ctx() };
    let own = jobs.ask_video(&question(), CLIP, &asked.planner(), &ctx);
    assert_eq!((own, asked.sent()), (Ok(VideoAnswer::Running { job: job("job_1") }), [1, 0, 0]));
}

#[test]
fn what_an_account_was_answered_is_its_own_also_after_a_restart() {
    let asked = Asked::new();
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    let id = asked.start(&jobs, "a").unwrap();
    asked.h.transport.answer(status("job_1", "completed", &answer()));
    asked.follow(&jobs, "a", &id).unwrap();
    assert!(jobs.runs().is_empty() && asked.h.storage.text(CloudStateFile::PendingRuns).contains("job_1"));

    // The one that signs in next may have the number it had, and pays for its own answer.
    asked.h.account.becomes(1, Some(account(2)));
    asked.h.transport.answer(accepted("job_2"));
    let own = asked.start(&asked.started(), "a").unwrap();
    assert_eq!((own.state, asked.sent()), (running("job_2", None), [2, 1, 0]));

    // The first one gets what it paid for.
    asked.h.account.becomes(1, Some(account(1)));
    asked.h.transport.answer(status("job_1", "completed", &answer()));
    let again = asked.start(&asked.started(), "a").unwrap();
    assert!(matches!(&again.state, VideoState::Answered { job: by, .. } if *by == job("job_1")), "{again:?}");
    assert_eq!(asked.sent(), [2, 2, 0]);
}

#[test]
fn a_question_is_found_by_its_request_id_however_many_were_answered_since() {
    const QUESTIONS: usize = 65;
    let asked = Asked::new();
    let jobs = asked.started();
    let ids: Vec<_> = (0..QUESTIONS)
        .map(|n| {
            let call = CloudToolCall::video_question(&format!("question {n}"), None)
                .with_cut(CLIP, SourceRange::new(60_000, 120_000).unwrap())
                .unwrap();
            let id = format!("job_{n}");
            asked.h.transport.answer(accepted(&id));
            let started = jobs.start_video(caller("a"), &call, CLIP, &asked.planner(), &asked.h.ctx()).unwrap();
            asked.h.transport.answer(status(&id, "completed", &answer()));
            assert!(matches!(asked.follow(&jobs, "a", &started), Ok(VideoState::Answered { .. })));
            started
        })
        .collect();
    assert_eq!(asked.sent(), [QUESTIONS, QUESTIONS, 0]);

    // Only so many answers stay in memory. The oldest is read from its job again, which is free.
    for (jobs, read) in [(jobs, 1), (asked.started(), 2)] {
        asked.h.transport.answer(status("job_0", "completed", &answer()));
        let first = asked.follow(&jobs, "a", &ids[0]);
        assert!(matches!(&first, Ok(VideoState::Answered { job: by, .. }) if *by == job("job_0")), "{first:?}");
        assert_eq!(asked.follow(&jobs, "b", &ids[0]), Err(DomainError::UnknownRequest), "it is still not another's");
        assert_eq!(asked.sent(), [QUESTIONS, QUESTIONS + read, 0]);
    }
}

#[test]
fn a_call_that_cannot_be_put_on_record_as_waiting_for_a_question_is_told_so() {
    let asked = Asked::new();
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    let id = asked.start(&jobs, "a").unwrap();
    let ambiguous = MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Timeout };
    let failures = [
        (MutationFailure::definite(StorageFailure::Interrupted), DomainError::Storage(StorageFailure::Interrupted)),
        (ambiguous, DomainError::StorageUnconfirmed),
    ];
    // While its job runs, and once that has ended.
    for ended in [false, true] {
        if ended {
            asked.h.transport.answer(status("job_1", "completed", &answer()));
            asked.follow(&jobs, "a", &id).unwrap();
        }
        for (failure, told) in &failures {
            asked.h.storage.fail_next_write(failure.clone());
            let refused = asked.start(&jobs, "b").unwrap_err();
            assert_eq!((&refused, VideoFailure::from(refused.clone()).code()), (told, "unavailable"));
            assert_eq!(asked.follow(&jobs, "b", &id), Err(DomainError::UnknownRequest), "no more than after a restart");
        }
    }
    assert!(matches!(asked.follow(&jobs, "a", &id), Ok(VideoState::Answered { .. })), "the other call has its answer");

    // Once it can be written it is, and it is found again.
    let b = asked.start(&jobs, "b").unwrap();
    assert_eq!(b.request_id, id.request_id);
    let jobs = asked.started();
    asked.h.transport.answer(status("job_1", "completed", &answer()));
    assert!(matches!(asked.follow(&jobs, "b", &b), Ok(VideoState::Answered { cached: true, .. })));

    // A call that gave up and asks again stays given up when that cannot be written.
    assert_eq!(asked.cancel(&jobs, "b", &b), Ok(VideoState::Cancelled));
    asked.h.storage.fail_next_write(failures[0].0.clone());
    assert_eq!(asked.start(&jobs, "b"), Err(failures[0].1.clone()));
    assert_eq!(asked.follow(&jobs, "b", &b), Ok(VideoState::Cancelled));
    assert_eq!(asked.sent()[0], 1);
}

#[test]
fn a_call_that_cannot_join_a_running_question_leaves_it_to_the_one_that_asked() {
    let asked = Asked::new();
    asked.h.transport.answer(accepted("job_1"));
    let jobs = asked.started();
    let id = asked.start(&jobs, "a").unwrap();
    let failure = || MutationFailure::definite(StorageFailure::Interrupted);
    asked.h.storage.fail_next_write(failure());
    asked.start(&jobs, "b").unwrap_err();
    assert_eq!(jobs.runs()[0].asked_by, [VideoAsk { caller: Some(caller("a")), gave_up: false }]);

    // The application itself finds a question by what it asks: it needs no request id on record.
    asked.h.storage.fail_next_write(failure());
    let own = jobs.ask_video(&question(), CLIP, &asked.planner(), &asked.h.ctx());
    assert_eq!(own, Ok(VideoAnswer::Running { job: job("job_1") }));
    assert_eq!(asked.cancel(&jobs, "a", &id), Ok(VideoState::Cancelled));
    assert_eq!(asked.sent(), [1, 0, 0], "it still waits for the answer");
}
