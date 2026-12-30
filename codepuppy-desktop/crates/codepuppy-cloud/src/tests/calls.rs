//! Which call a stop reaches, and when a paid answer counts as with the user.

use std::path::PathBuf;

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, EngineGeneration, RequestId};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};

use super::{Harness, account, epoch, job};
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService, DispatchOutcome, PendingState};
use crate::limits::CheckedLimits;
use crate::tasks::TaskOrder;
use crate::tools::{CloudRequestPlanner, CloudToolCall, FirstPartyCloudTool, UploadConsentLedger};
use crate::{
    ArtifactRef, CallAnswer, CallsUnderWay, CancelSignal, CloudContext, CloudTransportPort, DeliveryClaim, EngineCall,
    Hearer, JobNews, SavedImage, caller_of,
};

fn frame(generation: u64, frame: u64) -> EngineCall {
    EngineCall { generation: EngineGeneration::new(generation), frame: Some(frame) }
}

#[test]
fn a_stop_reaches_the_call_it_names_and_no_equal_one() {
    let calls = CallsUnderWay::default();
    let names = [frame(1, 7), frame(1, 8), frame(2, 7), EngineCall { frame: None, ..frame(1, 0) }];
    let running: Vec<_> = names.iter().map(|name| calls.accept(*name, epoch(1))).collect();
    let stopped = || running.iter().map(|one| one.signal().is_cancelled()).collect::<Vec<_>>();
    calls.stop(frame(1, 7));
    assert_eq!(stopped(), [true, false, false, false]);
    calls.stop(names[3]);
    assert_eq!(stopped(), [true, false, false, false], "a stop that names no call stops none");
    calls.engine_ended(EngineGeneration::new(1));
    assert_eq!(stopped(), [true, true, false, true], "with its engine every call ends, also one without a name");
}

#[test]
fn a_stop_after_its_call_is_kept_for_no_other() {
    let calls = CallsUnderWay::default();
    drop(calls.accept(frame(1, 7), epoch(1)));
    calls.stop(frame(1, 7));
    assert!(!calls.accept(frame(1, 7), epoch(1)).signal().is_cancelled());
}

/// The engine asked, took it back and ended, and only then the thread that answers it comes to run: it sends nothing,
/// and there is nothing on record of it.
#[test]
fn what_was_taken_back_before_anybody_began_to_answer_it_is_never_sent() {
    for (is_taken_back, has_ended) in [(true, false), (false, true), (true, true)] {
        let what = format!("taken back: {is_taken_back}, the engine ended: {has_ended}");
        let h = Harness::new(1);
        let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
        let planner = CloudRequestPlanner::new(&limits, &consents);
        let service = CloudJobService::load(h.storage.as_ref()).unwrap();
        let calls = CallsUnderWay::default();
        let accepted = calls.accept(frame(1, 7), epoch(1));
        if is_taken_back {
            calls.stop(frame(1, 7));
        }
        if has_ended {
            calls.engine_ended(EngineGeneration::new(1));
        }
        let line = Stoppable(&h, accepted.signal(), None);
        let ctx = CloudContext { transport: &line, ..h.ctx() };
        for tool in [FirstPartyCloudTool::Vision, FirstPartyCloudTool::Dispatch] {
            let CallAnswer { outcome, owed, .. } =
                service.call(&asked(tool), accepted.hearer(), &planner, &ctx).unwrap();
            assert_eq!((outcome, owed), (DispatchOutcome::CancelledBeforeSend, None), "{what}");
        }
        assert_eq!((h.transport.send_count(), service.runs()), (0, Vec::new()), "{what}");
    }
}

/// What an engine asked for last may be read after it was let go. That ends nothing twice and is no call of anybody.
#[test]
fn a_call_of_an_engine_that_is_gone_is_stopped_as_it_comes_and_leaves_nothing() {
    let calls = CallsUnderWay::default();
    let outlives_it = calls.accept(frame(1, 7), epoch(1));
    calls.engine_ended(EngineGeneration::new(1));
    let gone = format!("{calls:?}");
    let late = calls.accept(frame(1, 8), epoch(1));
    assert!(late.signal().is_cancelled());
    assert!(!calls.accept(frame(2, 8), epoch(1)).signal().is_cancelled(), "the next engine is another");
    drop((outlives_it, late));
    assert_eq!(format!("{calls:?}"), gone, "of its calls nothing is kept");
}

#[test]
fn a_sign_in_ends_the_waits_of_the_one_before() {
    let calls = CallsUnderWay::default();
    let (before, now) = (calls.accept(frame(1, 1), epoch(1)), calls.accept(frame(1, 2), epoch(2)));
    calls.account_is(epoch(2));
    assert!(before.signal().is_cancelled() && !now.signal().is_cancelled());
    let all = calls.accept(frame(3, 1), epoch(2));
    calls.stop_all();
    assert!(now.signal().is_cancelled() && all.signal().is_cancelled());
}

#[test]
fn one_tool_call_is_one_caller_and_two_equal_ones_stay_two() {
    let asked = |session, call, message| caller_of("/project", session, "build", call, message);
    assert_eq!(asked("ses_1", "call_1", "msg_1"), asked("ses_1", "call_1", "msg_1"));
    for other in [("ses_2", "call_1", "msg_1"), ("ses_1", "call_2", "msg_1"), ("ses_1", "call_1", "msg_2")] {
        assert_ne!(asked("ses_1", "call_1", "msg_1"), asked(other.0, other.1, other.2), "{other:?}");
    }
}

/// The scripted cloud, over a line whose caller may stop waiting. It has the file of an image, or not.
struct Stoppable<'a>(&'a Harness, CancelSignal, Option<&'static [u8]>);

impl CloudTransportPort for Stoppable<'_> {
    fn send(&self, request: &crate::DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
        self.0.transport.send(request)
    }

    fn is_cancelled(&self) -> bool {
        self.1.is_cancelled()
    }

    fn looks_up_requests(&self) -> bool {
        false
    }

    fn read_artifact(&self, _: AccountEpoch, _: &ArtifactRef) -> Result<Vec<u8>, MutationFailure<CloudFailure>> {
        self.2.map(<[u8]>::to_vec).ok_or(MutationFailure::definite(CloudFailure::NotFound))
    }

    fn reconcile_by_request_id(&self, _: AccountEpoch, _: &RequestId) -> crate::ReconcileFinding {
        crate::ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport }
    }
}

const IMAGE: &[u8] = br#"{"width":64,"height":64,"artifacts":[{"schemaVersion":1,"id":"art_1","size":3,
    "contentRef":{"kind":"http-stream","url":"/v1/cloud/artifacts/art_1/content"}}]}"#;

/// A call of `tool` one tool call of an engine makes.
fn asked(tool: FirstPartyCloudTool) -> CloudToolCall {
    let mut call = CloudToolCall::new(tool, br#"{"prompt":"cat"}"#.to_vec());
    call.caller = Some(caller_of("/project", "ses_1", "build", "call_1", "msg_1"));
    call.order = (tool == FirstPartyCloudTool::ImageGenerate).then(|| TaskOrder {
        kind: None,
        folder: CanonicalDirectory::new("/tmp").unwrap(),
        session: None,
        run: None,
    });
    call
}

/// Saves the image `answer` is about, as the reply to the call that asked for it does.
fn save(
    service: &CloudJobService,
    request: &RequestId,
    claim: Option<DeliveryClaim>,
    ctx: &CloudContext<'_>,
) -> Option<SavedImage> {
    let write = |(), _: &ArtifactRef, _: &[u8]| Ok((PathBuf::from("/tmp/cat.png"), String::from("cat.png")));
    service.deliver_generated_image(request, epoch(1), IMAGE, false, claim, ctx, |_| Ok(()), write).ok()
}

/// What a paid call of `tool` leaves on record once `hearer` was told, was `stopped` meanwhile, and has the file or not.
fn told(tool: FirstPartyCloudTool, hearer: Hearer, stopped: bool, is_saved: bool) -> (bool, bool) {
    let h = Harness::new(1);
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Body(IMAGE.to_vec())));
    let line = Stoppable(&h, CancelSignal::new(), is_saved.then_some(b"cat"));
    let ctx = CloudContext { transport: &line, ..h.ctx() };
    let CallAnswer { outcome, claim, owed, .. } = service.call(&asked(tool), hearer, &planner, &ctx).unwrap();
    let DispatchOutcome::Answered { request_id, .. } = outcome else { panic!("{outcome:?}") };
    let is_file = tool == FirstPartyCloudTool::ImageGenerate;
    assert_eq!(claim.is_some(), is_file, "only a file is fetched by somebody");
    let saved = is_file.then(|| save(&service, &request_id, claim, &ctx)).flatten();
    assert_eq!(saved.is_some(), is_file && is_saved);
    if stopped {
        line.1.cancel();
    }
    let by_pipe = service.told(owed, saved.as_ref(), &ctx);
    assert!(by_pipe.as_ref().is_none_or(|request| *request == request_id));
    (service.run(&request_id).is_some(), by_pipe.is_some())
}

#[test]
fn a_paid_answer_is_with_the_user_once_it_was_told_and_its_file_is_saved() {
    use FirstPartyCloudTool::{ImageGenerate, Vision};
    use Hearer::{Caller, Engine};
    // (is it still on record, is it left to the pipe)
    assert_eq!(told(Vision, Caller, false, false), (false, false), "whoever asked has the words");
    assert_eq!(told(Vision, Engine, false, false), (true, true), "until the pipe took them");
    assert_eq!(told(Vision, Engine, true, false), (true, false), "nobody takes them any more");
    for hearer in [Caller, Engine] {
        assert_eq!(told(ImageGenerate, hearer, false, false), (true, false), "{hearer:?}: words are no image");
        assert_eq!(told(ImageGenerate, hearer, true, true), (true, false), "{hearer:?}: nobody heard where it is");
    }
    assert_eq!(told(ImageGenerate, Caller, false, true), (false, false));
    assert_eq!(told(ImageGenerate, Engine, false, true), (true, true));
}

/// The engine went without hearing of the image that was saved for it, and the user moved the file. The same call
/// comes again and gets words about a failure: those are not the image, whatever was saved before.
#[test]
fn an_image_that_was_saved_once_is_no_proof_for_an_answer_that_has_none() {
    let h = Harness::new(1);
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Body(IMAGE.to_vec())));
    let there = Stoppable(&h, CancelSignal::new(), Some(b"cat"));
    let gone = Stoppable(&h, CancelSignal::new(), None);
    let ask = |line: &Stoppable<'_>| {
        let ctx = CloudContext { transport: line, ..h.ctx() };
        let call = asked(FirstPartyCloudTool::ImageGenerate);
        let CallAnswer { outcome, claim, owed, .. } = service.call(&call, Hearer::Engine, &planner, &ctx).unwrap();
        let DispatchOutcome::Answered { request_id, .. } = outcome else { panic!("{outcome:?}") };
        let saved = save(&service, &request_id, claim, &ctx);
        (saved.is_some(), service.told(owed, saved.as_ref(), &ctx), request_id)
    };
    let (is_saved, left_to_the_pipe, request) = ask(&there);
    assert_eq!((is_saved, left_to_the_pipe.as_ref()), (true, Some(&request)), "the pipe, which is gone");
    assert_eq!(ask(&gone), (false, None, request.clone()), "the failure is not told as the image");
    assert!(service.run(&request).is_some(), "and what was paid for stays on record");
    assert_eq!(h.transport.send_count(), 1);
}

/// An answer that cannot be read was paid for all the same, and has reached nobody.
#[test]
fn an_answer_nobody_can_read_is_a_lost_result_and_never_paid_for_again() {
    let h = Harness::new(1);
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let call = asked(FirstPartyCloudTool::WebSearch);
    let mut requests = Vec::new();
    for _ in 0..2 {
        // Also after a restart.
        let service = CloudJobService::load(h.storage.as_ref()).unwrap();
        h.transport.answer(Ok(CloudAnswer::Body(b"<<<not json>>>".to_vec())));
        let CallAnswer { outcome, owed, .. } = service.call(&call, Hearer::Engine, &planner, &h.ctx()).unwrap();
        assert_eq!(owed, None, "there is nothing to hand over");
        let DispatchOutcome::ReceivedWithoutResult { request_id } = outcome else { panic!("{outcome:?}") };
        assert!(service.run(&request_id).is_none());
        let lost = service.ledger().document.lost_results.clone();
        assert_eq!(lost.iter().map(|lost| &lost.request_id).collect::<Vec<_>>(), [&request_id]);
        requests.push(request_id);
    }
    assert_eq!((requests[0] == requests[1], h.transport.send_count()), (true, 1), "one request, one payment");
}

#[test]
fn a_task_an_engine_did_not_hear_of_is_found_again_by_the_same_call() {
    let h = Harness::new(1);
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_1") }));
    let caller = Some(caller_of("/project", "ses_1", "build", "call_1", "msg_1"));
    let call = CloudToolCall { caller, ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, b"{}".to_vec()) };
    let first = service.call(&call, Hearer::Engine, &planner, &h.ctx()).unwrap();
    assert_eq!(first.news, Some(JobNews::Accepted(job("job_1"))));
    let handed = service.told(first.owed, None, &h.ctx()).unwrap();
    // The pipe did not take it: the same call again finds the task and pays for no second one.
    let again = service.call(&call, Hearer::Engine, &planner, &h.ctx()).unwrap();
    assert_eq!((again.news, h.transport.send_count()), (Some(JobNews::Accepted(job("job_1"))), 1));
    service.note_handed_over(&handed, h.storage.as_ref());
    let kept = service.run(&handed).unwrap();
    assert!(!kept.awaiting_handover && matches!(kept.state, PendingState::Accepted { .. }), "it runs on");
    assert_eq!(service.pollable(&account(1)).len(), 1);
}
