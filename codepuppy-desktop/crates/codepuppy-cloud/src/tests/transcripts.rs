//! The transcripts of attached videos: who is asked, what is uploaded, and what an answer means for each.

use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Sha256Digest};

use super::{Harness, account, epoch, job};
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService, ReconcileFinding};
use crate::limits::CheckedLimits;
use crate::tools::{CloudRequestPlanner, CloudRoute, CloudToolCall, UploadConsentLedger};
use crate::{AfterNews, DomainError, TranscriptNews, TranscriptState, TranscriptWork, Transcripts};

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
        self.h.transport.answer(said);
        let planner = CloudRequestPlanner::new(&self.limits, &self.consents);
        self.jobs.work_on_transcript(work, work.uploads().then_some(CLIP), &planner, &self.h.ctx())
    }

    /// Does what is due, which is one thing, with `said` for its answer.
    fn step(&mut self, said: Said) -> AfterNews {
        let [work] = self.due().try_into().unwrap();
        self.held.begun(&work);
        assert!(self.due().is_empty(), "it is on its way");
        let news = self.ask(&work, said);
        self.held.heard(&work, news, self.h.clock.monotonic())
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

fn making() -> AfterNews {
    AfterNews::Tell(TranscriptState::Making(job("job_clip")))
}

fn failed(why: &str) -> TranscriptState {
    TranscriptState::Failed(why.to_owned())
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
    assert_eq!(one.step(status("completed", Some("one\n\ntwo"))), AfterNews::Tell(ready.clone()));

    // The same footage needs no second upload, and a file the user let go no second question.
    assert_eq!((one.attach("b"), one.due().len(), one.uploads()), (Some(ready), 0, 1));
    let other = CloudToolCall::transcript_of(b"other.mp4", 3_000);
    one.consents.grant(epoch(1), Sha256Digest::hash_bytes(b"other.mp4"));
    one.held.begin("c", epoch(1), "file:///other.mp4");
    assert_eq!((one.read("c", other), one.held.asked().count(), one.due().len()), (None, 0, 1));
}

#[test]
fn a_video_that_gets_no_transcript_says_why() {
    let mut one = Attached::new();
    one.held.begin("a", epoch(1), "file:///a.txt");
    assert_eq!(one.read("a", None), Some(failed("the cloud makes no transcript of this file")));
    one.attach("a");
    assert_eq!(one.held.answered(&"a", false), Some(failed("the video was not to be uploaded")));
    assert_eq!((one.due().len(), one.held.asked().count(), one.uploads()), (0, 0, 0));

    one.attach("a");
    one.agree("a");
    let balance = CloudFailure::PaymentRequired { code: None };
    let why = balance.to_string();
    assert_eq!(one.step(refused(balance)), AfterNews::Tell(failed(&why)));
    for (phase, text, why) in [
        ("failed", None, "the job ended without a transcript"),
        ("completed", None, "the cloud answer does not match its contract"),
        ("completed", Some(" \n"), "it is empty"),
    ] {
        let mut one = Attached::new();
        one.attach("a");
        one.agree("a");
        one.step(accepted());
        one.h.clock.advance_millis(3_000);
        assert_eq!(one.step(status(phase, text)), AfterNews::Tell(failed(why)), "{phase}");
        assert!(one.due().is_empty());
    }
}

#[test]
fn an_upload_whose_answer_was_lost_is_taken_up_and_not_paid_for_again() {
    let mut one = Attached::new();
    one.attach("a");
    one.agree("a");
    one.h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    let gone = AfterNews::Tell(failed(&DomainError::Unreachable.to_string()));
    assert_eq!(one.step(lost()), gone, "nothing is known, so nothing is promised");
    assert_eq!((one.jobs.runs().len(), one.uploads()), (1, 1), "it stays on the record");
    one.attach("a");
    one.h.transport.find(ReconcileFinding::Received { job: Some(job("job_clip")) });
    assert_eq!((one.step(accepted()), one.uploads()), (making(), 1));
}

#[test]
fn a_video_taken_away_ends_its_own_job_and_no_other() {
    let mut one = Attached::new();
    one.attach("a");
    one.agree("a");
    let [upload] = one.due().try_into().unwrap();
    one.held.begun(&upload);
    assert_eq!(one.held.cancel(&"a", None), None);
    let news = one.ask(&upload, accepted());
    let now = one.h.clock.monotonic();
    assert_eq!(one.held.heard(&upload, news.clone(), now), AfterNews::Stop(job("job_clip")), "it is for nobody");

    // Attached again while the first upload is on its way: that one's end is not the end of the new one, whose own
    // upload takes the job up.
    one.attach("a");
    let refused = TranscriptNews::Failed(String::from("late"));
    assert_eq!(one.held.heard(&upload, refused, now), AfterNews::Nothing);
    assert_eq!(one.held.heard(&upload, news, now), AfterNews::Nothing);
    assert_eq!((one.step(accepted()), one.uploads()), (making(), 1));

    assert_eq!(one.held.cancel(&"a", Some(job("job_clip"))), Some(job("job_clip")));
    assert_eq!(one.held.cancel(&"a", Some(job("job_clip"))), None, "nothing here asked for that one");
}

#[test]
fn a_transcript_ends_with_the_account_it_is_made_for() {
    let mut one = Attached::new();
    one.attach("a");
    one.agree("a");
    assert_eq!(one.held.account_is(epoch(1)), Vec::new());
    assert_eq!(one.held.account_is(epoch(2)), [("a", failed(&DomainError::StaleEpoch.to_string()))]);
    assert!(one.due().is_empty() && one.uploads() == 0);
}
