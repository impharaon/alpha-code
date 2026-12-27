//! Which call a stop reaches, and when a paid answer counts as with the user.

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, RequestId};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};

use super::{Harness, account, epoch, job};
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService, DispatchOutcome, PendingState};
use crate::limits::CheckedLimits;
use crate::tasks::TaskOrder;
use crate::tools::{CloudRequestPlanner, CloudToolCall, FirstPartyCloudTool, UploadConsentLedger};
use crate::{
    CallAnswer, CallsUnderWay, CancelSignal, CloudContext, CloudTransportPort, EngineCall, Hearer, JobNews, caller_of,
};

fn frame(generation: u64, frame: u64) -> EngineCall {
    EngineCall { generation: EngineGeneration::new(generation), frame: Some(frame) }
}

#[test]
fn a_stop_reaches_the_call_it_names_and_no_equal_one() {
    let calls = CallsUnderWay::default();
    let signals: Vec<CancelSignal> = (0..4).map(|_| CancelSignal::new()).collect();
    let names = [frame(1, 7), frame(1, 8), frame(2, 7), EngineCall { frame: None, ..frame(1, 0) }];
    let _running: Vec<_> =
        names.iter().zip(&signals).map(|(name, signal)| calls.begin(*name, epoch(1), signal.clone())).collect();
    let stopped = || signals.iter().map(CancelSignal::is_cancelled).collect::<Vec<_>>();
    calls.stop(frame(1, 7));
    assert_eq!(stopped(), [true, false, false, false]);
    calls.stop(names[3]);
    assert_eq!(stopped(), [true, false, false, false], "a stop that names no call stops none");
    calls.engine_ended(EngineGeneration::new(1));
    assert_eq!(stopped(), [true, true, false, true], "with its engine every call ends, also one without a name");
}

#[test]
fn a_stop_before_its_call_counts_and_one_after_it_waits_for_nobody() {
    let calls = CallsUnderWay::default();
    let begun = |name| {
        let signal = CancelSignal::new();
        let under_way = calls.begin(name, epoch(1), signal.clone());
        (under_way, signal.is_cancelled())
    };
    calls.stop(frame(1, 7));
    let (early, was_stopped) = begun(frame(1, 7));
    assert!(was_stopped, "the engine gave it up before its worker began");
    drop(early);
    // It has ended: what comes now is late, and must not be kept for a call under the same frame.
    calls.stop(frame(1, 7));
    assert!(!begun(frame(1, 7)).1);
    // A frame of an engine that is gone is not one of the next engine.
    calls.stop(frame(1, 9));
    calls.engine_ended(EngineGeneration::new(1));
    assert!(!begun(frame(1, 9)).1 && !begun(frame(2, 9)).1);
    calls.stop(frame(2, 10));
    calls.stop_all();
    assert!(!begun(frame(2, 10)).1, "what was asked for is gone with everything else");
}

#[test]
fn nothing_is_kept_of_an_engine_that_is_gone() {
    let calls = CallsUnderWay::default();
    let outlives_it = calls.begin(frame(1, 7), epoch(1), CancelSignal::new());
    drop(calls.begin(frame(1, 8), epoch(1), CancelSignal::new()));
    calls.stop(frame(1, 9));
    calls.engine_ended(EngineGeneration::new(1));
    drop(outlives_it);
    assert_eq!(format!("{calls:?}"), format!("{:?}", CallsUnderWay::default()));
}

#[test]
fn a_sign_in_ends_the_waits_of_the_one_before() {
    let calls = CallsUnderWay::default();
    let (before, now, all) = (CancelSignal::new(), CancelSignal::new(), CancelSignal::new());
    let _before = calls.begin(frame(1, 1), epoch(1), before.clone());
    let _now = calls.begin(frame(1, 2), epoch(2), now.clone());
    calls.account_is(epoch(2));
    assert!(before.is_cancelled() && !now.is_cancelled());
    let _all = calls.begin(frame(3, 1), epoch(2), all.clone());
    calls.stop_all();
    assert!(now.is_cancelled() && all.is_cancelled());
}

#[test]
fn one_tool_call_is_one_caller_and_two_equal_ones_stay_two() {
    let asked = |session, call, message| caller_of("/project", session, "build", call, message);
    assert_eq!(asked("ses_1", "call_1", "msg_1"), asked("ses_1", "call_1", "msg_1"));
    for other in [("ses_2", "call_1", "msg_1"), ("ses_1", "call_2", "msg_1"), ("ses_1", "call_1", "msg_2")] {
        assert_ne!(asked("ses_1", "call_1", "msg_1"), asked(other.0, other.1, other.2), "{other:?}");
    }
}

/// The scripted cloud, over a line whose caller may stop waiting.
struct Stoppable<'a>(&'a Harness, CancelSignal);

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

    fn reconcile_by_request_id(
        &self,
        _: codepuppy_contracts::entities::AccountEpoch,
        _: &RequestId,
    ) -> crate::ReconcileFinding {
        crate::ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport }
    }
}

/// What a paid call of `tool` leaves on record once `hearer` was told, was `stopped` meanwhile, and has the file or not.
fn told(tool: FirstPartyCloudTool, hearer: Hearer, stopped: bool, is_saved: bool) -> (bool, bool) {
    let h = Harness::new(1);
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let image = br#"{"width":64,"height":64,"artifacts":[{"schemaVersion":1,"id":"art_1","size":3,
        "contentRef":{"kind":"http-stream","url":"/v1/cloud/artifacts/art_1/content"}}]}"#;
    h.transport.answer(Ok(CloudAnswer::Body(image.to_vec())));
    let line = Stoppable(&h, CancelSignal::new());
    let ctx = CloudContext { transport: &line, ..h.ctx() };
    let mut call = CloudToolCall::new(tool, br#"{"prompt":"cat"}"#.to_vec());
    call.order = (tool == FirstPartyCloudTool::ImageGenerate).then(|| TaskOrder {
        kind: None,
        folder: CanonicalDirectory::new("/tmp").unwrap(),
        session: None,
    });
    let CallAnswer { outcome, claim, owed, .. } = service.call(&call, hearer, &planner, &ctx).unwrap();
    let DispatchOutcome::Answered { request_id, .. } = outcome else { panic!("{outcome:?}") };
    assert_eq!(claim.is_some(), tool == FirstPartyCloudTool::ImageGenerate, "only a file is fetched by somebody");
    if is_saved && let Some(run) = service.ledger().document.runs.iter_mut().find(|run| run.request_id == request_id) {
        run.saved_file = Some(String::from("cat.png"));
    }
    if stopped {
        line.1.cancel();
    }
    let by_pipe = service.told(owed, &ctx);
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
    let handed = service.told(first.owed, &h.ctx()).unwrap();
    // The pipe did not take it: the same call again finds the task and pays for no second one.
    let again = service.call(&call, Hearer::Engine, &planner, &h.ctx()).unwrap();
    assert_eq!((again.news, h.transport.send_count()), (Some(JobNews::Accepted(job("job_1"))), 1));
    service.note_handed_over(&handed, h.storage.as_ref());
    let kept = service.run(&handed).unwrap();
    assert!(!kept.awaiting_handover && matches!(kept.state, PendingState::Accepted { .. }), "it runs on");
    assert_eq!(service.pollable(&account(1)).len(), 1);
}
