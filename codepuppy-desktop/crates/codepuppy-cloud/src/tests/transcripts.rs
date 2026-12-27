//! The transcripts of attached videos: who is asked, what is uploaded, and what an answer means for each.

use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Sha256Digest};

use super::{Harness, account, epoch, job};
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService, ReconcileFinding};
use crate::limits::CheckedLimits;
use crate::tools::{CloudRequestPlanner, CloudRoute, CloudToolCall, UploadConsentLedger};
use crate::{DomainError, NoTranscript, SendObservation, TranscriptNews, TranscriptState, TranscriptWork, Transcripts};

const CLIP: &[u8] = b"clip.mp4";
type Said = Result<CloudAnswer, MutationFailure<CloudFailure>>;

struct Attached {
    h: Harness,
    jobs: CloudJobService,
    limits: CheckedLimits,
    consents: UploadConsentLedger,
    held: Transcripts<&'static str>,
}

impl Attached {
    fn new() -> Self {
        let h = Harness::new(1);
        let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
        let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
        Self { h, jobs, limits, consents, held: Transcripts::default() }
    }

    /// Attaches the clip to the chat `key`; the account is signed in as `epoch(1)`.
    fn attach(&mut self, key: &'static str) -> Option<TranscriptState> {
        self.held.begin(key, epoch(1), "file:///a.mp4");
        self.read(key, CloudToolCall::transcript_of(CLIP, 3_000))
    }

    fn read(&mut self, key: &'static str, call: Option<CloudToolCall>) -> Option<TranscriptState> {
        self.held.read(&key, call, (&self.jobs, Some(&account(1))), &self.consents)
    }

    /// The user agrees to the upload of the clip attached as `key`.
    fn agree(&mut self, key: &'static str) {
        self.consents.grant(epoch(1), Sha256Digest::hash_bytes(CLIP));
        assert_eq!(self.held.answered(&key, true), None);
    }

    fn due(&self) -> Vec<TranscriptWork<&'static str>> {
        self.held.due(self.h.clock.monotonic())
    }

    fn ask(&self, work: &TranscriptWork<&'static str>, said: Said) -> TranscriptNews {
        self.ask_observed(work, SendObservation { answer: said, retry_after_s: None, never_sent: false })
    }

    fn ask_observed(&self, work: &TranscriptWork<&'static str>, said: SendObservation) -> TranscriptNews {
        self.h.transport.answer_observed(said);
        self.work_on(work)
    }

    fn work_on(&self, work: &TranscriptWork<&'static str>) -> TranscriptNews {
        let planner = CloudRequestPlanner::new(&self.limits, &self.consents);
        self.jobs.work_on_transcript(work, work.uploads().then_some(CLIP), &planner, &self.h.ctx())
    }

    /// Does what is due, which is one thing, with `said` for its answer.
    fn step(&mut self, said: Said) -> Option<TranscriptState> {
        let [work] = self.due().try_into().unwrap();
        self.held.begun(&work);
        assert!(self.due().is_empty(), "it is on its way");
        let news = self.ask(&work, said);
        self.held.heard(&work, news, self.h.clock.monotonic())
    }

    /// Attaches the clip to `key` while its job is made for another: nothing is sent for it.
    fn join(&mut self, key: &'static str) {
        self.attach(key);
        let work = self.due().into_iter().find(|work| work.key == key).unwrap();
        self.held.begun(&work);
        let news = self.work_on(&work);
        assert_eq!((self.held.heard(&work, news, self.h.clock.monotonic()), self.uploads()), (making(), 1));
    }

    fn uploads(&self) -> usize {
        self.h.transport.sent_on(CloudRoute::VideoUnderstand)
    }
}

fn accepted() -> Said {
    Ok(CloudAnswer::Accepted { job: job("job_clip") })
}

fn status(phase: &str, text: Option<&str>) -> Said {
    let result = text.map_or(serde_json::Value::Null, |text| {
        serde_json::json!({
            "schema_version": 1, "model": "gemini", "model_revision": "r1",
            "source_range": { "start_ms": 0, "end_ms": 3000 }, "usage": { "input_tokens": 7, "output_tokens": 3 },
            "response": { "kind": "inline", "text": text },
        })
    });
    let said = serde_json::json!({
        "schema_version": 1, "job_id": "job_clip", "status": phase, "result": result, "error": null,
    });
    Ok(CloudAnswer::Body(said.to_string().into_bytes()))
}

fn lost() -> Said {
    Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Timeout })
}

fn refused(failure: CloudFailure) -> Said {
    Err(MutationFailure::Definite { error: failure })
}

fn making() -> Option<TranscriptState> {
    Some(TranscriptState::Making(job("job_clip")))
}

const fn failed(why: NoTranscript) -> Option<TranscriptState> {
    Some(TranscriptState::Failed(why))
}

#[test]
fn a_video_is_uploaded_once_the_user_agreed_and_its_job_is_asked_about_now_and_then() {
    let mut one = Attached::new();
    assert_eq!((one.attach("a"), one.held.asked().count(), one.due().len()), (None, 1, 0), "the user is asked first");
    one.agree("a");
    assert_eq!((one.held.asked().count(), one.due().len()), (0, 1));
    assert_eq!((one.step(accepted()), one.uploads()), (making(), 1));
    assert!(one.due().is_empty(), "a job is left alone for a while");
    one.h.clock.advance_millis(3_000);
    assert_eq!(one.step(lost()), making(), "a job goes on without an answer");
    one.h.clock.advance_millis(3_000);
    assert_eq!(one.step(refused(CloudFailure::RateLimited)), making(), "one asked to slow down asks later");
    one.h.clock.advance_millis(3_000);
    let ready = TranscriptState::Ready { text: String::from("one\n\ntwo"), sentences: 2 };
    assert_eq!(one.step(status("completed", Some("one\n\ntwo"))), Some(ready.clone()));

    // The same footage needs no second upload, and a file the user let go no second question.
    assert_eq!((one.attach("b"), one.due().len(), one.uploads()), (Some(ready), 0, 1));
    let other = CloudToolCall::transcript_of(b"other.mp4", 3_000);
    one.consents.grant(epoch(1), Sha256Digest::hash_bytes(b"other.mp4"));
    one.held.begin("c", epoch(1), "file:///other.mp4");
    assert_eq!((one.read("c", other), one.held.asked().count(), one.due().len()), (None, 0, 1));
}

/// How long the cloud wants to hear nothing is its to say; without that a job is left alone for a moment.
#[test]
fn a_job_is_left_alone_for_as_long_as_the_cloud_wants() {
    let mut one = Attached::new();
    one.attach("a");
    one.agree("a");
    one.step(accepted());
    for (wanted, seconds) in [(Some(30), 30), (Some(1), 3), (None, 3)] {
        one.h.clock.advance_millis(30_000);
        let [work] = one.due().try_into().unwrap();
        one.held.begun(&work);
        let answer = refused(CloudFailure::RateLimited);
        let news = one.ask_observed(&work, SendObservation { answer, retry_after_s: wanted, never_sent: false });
        let now = one.h.clock.monotonic();
        assert_eq!(one.held.heard(&work, news, now), making());
        one.h.clock.advance_millis(seconds * 1_000 - 1);
        assert_eq!(one.due().len(), 0, "{wanted:?}");
        one.h.clock.advance_millis(1);
        assert_eq!(one.due().len(), 1, "{wanted:?}");
    }

    // An answer without that wish ends it, whoever asked.
    one.join("b");
    let answer = refused(CloudFailure::RateLimited);
    let [work] = one.due().try_into().unwrap();
    one.held.begun(&work);
    let news = one.ask_observed(&work, SendObservation { answer, retry_after_s: Some(30), never_sent: false });
    let now = one.h.clock.monotonic();
    one.held.heard(&work, news, now);
    for _ in 0..2 {
        one.h.clock.advance_millis(3_000);
        assert_eq!(one.due().iter().map(|work| work.key).collect::<Vec<_>>(), ["b"]);
        assert_eq!(one.step(status("running", None)), making());
    }
}

#[test]
fn a_video_that_gets_no_transcript_says_why() {
    let mut one = Attached::new();
    one.held.begin("a", epoch(1), "file:///a.txt");
    assert_eq!(one.read("a", None), failed(NoTranscript::NotMade));
    one.attach("a");
    assert_eq!(one.held.answered(&"a", false), failed(NoTranscript::NotAllowed));
    assert_eq!((one.due().len(), one.held.asked().count(), one.uploads()), (0, 0, 0));

    one.attach("a");
    one.agree("a");
    let balance = CloudFailure::PaymentRequired { code: None };
    assert_eq!(one.step(refused(balance.clone())), failed(NoTranscript::Refused(balance)));
    for (phase, text, why) in [
        ("failed", None, NoTranscript::Ended),
        ("completed", None, NoTranscript::Failed(DomainError::ContractIncompatible)),
        ("completed", Some(" \n"), NoTranscript::Empty),
    ] {
        let mut one = Attached::new();
        one.attach("a");
        one.agree("a");
        one.step(accepted());
        one.h.clock.advance_millis(3_000);
        assert_eq!(one.step(status(phase, text)), failed(why), "{phase}");
        assert!(one.due().is_empty());
    }
}

#[test]
fn an_upload_whose_answer_was_lost_is_taken_up_and_not_paid_for_again() {
    let mut one = Attached::new();
    one.attach("a");
    one.agree("a");
    one.h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    let gone = failed(NoTranscript::Failed(DomainError::Unreachable));
    assert_eq!(one.step(lost()), gone, "nothing is known, so nothing is promised");
    assert_eq!((one.jobs.runs().len(), one.uploads()), (1, 1), "it stays on the record");
    one.attach("a");
    one.h.transport.find(ReconcileFinding::Received { job: Some(job("job_clip")) });
    assert_eq!((one.step(accepted()), one.uploads()), (making(), 1));
}

/// A job number that comes after its video was taken away is for whoever has the same video by then, and is stopped
/// when nobody has.
#[test]
fn a_job_that_comes_late_is_for_whoever_waits_by_then() {
    for is_attached_again in [false, true] {
        let mut one = Attached::new();
        one.attach("a");
        one.agree("a");
        let [upload] = one.due().try_into().unwrap();
        one.held.begun(&upload);
        one.held.cancel(&"a");
        let news = one.ask(&upload, accepted());
        assert_eq!(one.held.unwanted(), [], "there is no job yet");
        if is_attached_again {
            one.held.begin("a", epoch(1), "file:///a.mp4");
        }
        let now = one.h.clock.monotonic();
        assert_eq!(one.held.heard(&upload, news, now), None, "that one was taken away");
        if is_attached_again {
            // It is still being read: this may be its job.
            assert_eq!((one.held.unwanted(), one.held.let_go(&job("job_clip"))), (Vec::new(), false));
            one.held.cancel(&"a");
        }
        assert_eq!(one.held.unwanted(), [job("job_clip")]);
        assert!(one.held.let_go(&job("job_clip")));
        assert_eq!(one.held.unwanted(), [], "it is told once");
    }

    // The end of the first upload is not the end of the one that is attached by then, which takes the job up.
    let mut one = Attached::new();
    one.attach("a");
    one.agree("a");
    let [upload] = one.due().try_into().unwrap();
    one.held.begun(&upload);
    one.attach("a");
    let now = one.h.clock.monotonic();
    assert_eq!(one.held.heard(&upload, TranscriptNews::Failed(NoTranscript::Unreadable), now), None);
    let news = one.ask(&upload, accepted());
    assert_eq!(one.held.heard(&upload, news, now), None);
    assert_eq!((one.step(accepted()), one.uploads(), one.held.unwanted()), (making(), 1, Vec::new()));
    // Another video is no reason to go on with it.
    one.held.begin("a", epoch(1), "file:///other.mp4");
    one.read("a", CloudToolCall::transcript_of(b"other.mp4", 3_000));
    assert_eq!(one.held.unwanted(), [job("job_clip")]);
    // What an account asked for is its own, also when nobody waits: another one stops nothing.
    one.held.account_is(epoch(2));
    assert_eq!(one.held.unwanted(), []);
}

/// The same video in two projects is one job, which ends with the last of them.
#[test]
fn a_job_two_projects_wait_for_is_stopped_when_both_have_left() {
    let mut one = Attached::new();
    one.attach("a");
    one.agree("a");
    assert_eq!(one.step(accepted()), making());
    one.join("b");
    one.held.cancel(&"a");
    assert_eq!((one.held.unwanted(), one.held.let_go(&job("job_clip"))), (Vec::new(), false), "b waits for it");
    one.h.clock.advance_millis(3_000);
    assert_eq!(one.step(status("running", None)), making());
    one.held.cancel(&"b");
    assert_eq!(one.held.unwanted(), [job("job_clip")]);

    // It is stopped, and whoever attaches the video after that has a job of his own.
    assert!(one.held.let_go(&job("job_clip")));
    one.jobs.leave(&job("job_clip"), &account(1), one.h.storage.as_ref()).unwrap();
    one.h.transport.answer(status("cancelled", None));
    let planner = CloudRequestPlanner::new(&one.limits, &one.consents);
    one.jobs.look(&one.jobs.runs(), &planner, &one.h.ctx());
    assert_eq!((one.h.transport.sent_on(CloudRoute::JobCancel), one.jobs.runs().len()), (1, 0));
    one.attach("a");
    let next = Some(TranscriptState::Making(job("job_next")));
    assert_eq!((one.step(Ok(CloudAnswer::Accepted { job: job("job_next") })), one.uploads()), (next, 2));
}

/// A tool call that asked the same is another who waits.
#[test]
fn a_job_a_tool_call_waits_for_as_well_is_not_stopped_because_the_video_was_taken_away() {
    let mut one = Attached::new();
    one.attach("a");
    one.agree("a");
    one.step(accepted());
    let (caller, call) = (Sha256Digest::hash_bytes(b"call_1"), CloudToolCall::transcript_of(CLIP, 3_000).unwrap());
    let planner = CloudRequestPlanner::new(&one.limits, &one.consents);
    let asked = one.jobs.start_video(caller, &call, CLIP, &planner, &one.h.ctx()).unwrap();
    one.jobs.leave(&job("job_clip"), &account(1), one.h.storage.as_ref()).unwrap();
    assert_eq!(one.jobs.unwanted(&account(1)), []);
    one.h.transport.answer(status("cancelled", None));
    one.jobs.cancel_video(caller, &asked.request_id, &planner, &one.h.ctx()).unwrap();
    assert_eq!((one.h.transport.sent_on(CloudRoute::JobCancel), one.jobs.runs().len()), (1, 0));
}

#[test]
fn a_transcript_ends_with_the_account_it_is_made_for() {
    let mut one = Attached::new();
    one.attach("a");
    one.agree("a");
    assert_eq!(one.held.account_is(epoch(1)), Vec::new());
    let left = TranscriptState::Failed(NoTranscript::Failed(DomainError::StaleEpoch));
    assert_eq!(one.held.account_is(epoch(2)), [("a", left)]);
    assert!(one.due().is_empty() && one.uploads() == 0);
}
