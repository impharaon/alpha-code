//! When the tasks of an account are looked after, and what a look at them means.

use codepuppy_contracts::entities::{CanonicalDirectory, CloudJobId, EngineGeneration, SessionId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use serde_json::{Value, json};

use super::{Harness, account, epoch, job};
use crate::activity::{JobPhase, Stopping};
use crate::delivery::Attempt;
use crate::jobs::{CloudAnswer, CloudFailure, CloudJobService};
use crate::limits::CheckedLimits;
use crate::tasks::TaskOrder;
use crate::tools::{CloudRequestPlanner, CloudRoute, CloudToolCall, FirstPartyCloudTool, UploadConsentLedger};
use crate::{AccountEpochPort, DomainError, Errand, Heard, Hearer, PendingRun, TaskFollower};

fn asks<T>(ask: impl FnOnce(&CloudRequestPlanner<'_>) -> T) -> T {
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    ask(&CloudRequestPlanner::new(&limits, &consents))
}

/// Starts the task `id`; what it makes is wanted in a folder when it `is_ordered`.
fn started(h: &Harness, service: &CloudJobService, id: &str, is_ordered: bool) -> CloudJobId {
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job(id) }));
    let folder = CanonicalDirectory::new("/work/notes").unwrap();
    let call = CloudToolCall {
        order: is_ordered.then_some(TaskOrder { kind: None, folder, session: None }),
        ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, json!({ "kind": id }).to_string().into_bytes())
    };
    asks(|planner| service.dispatch(&call, planner, &h.ctx())).unwrap();
    job(id)
}

fn status(id: &str, phase: &str) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
    let value = json!({
        "schema_version": 1, "job_id": id, "status": phase, "accepted": phase == "cancelling",
        "result": Value::Null, "error": null,
    });
    Ok(CloudAnswer::Body(value.to_string().into_bytes()))
}

#[test]
fn tasks_are_asked_about_soon_then_seldom_and_many_no_more_often_than_one() {
    let h = Harness::new(1);
    let (service, mut follower) = (CloudJobService::load(h.storage.as_ref()).unwrap(), TaskFollower::default());
    let pause = |follower: &mut TaskFollower| {
        follower.looked(h.clock.monotonic(), &Heard::default());
        let mut seconds = 0;
        while follower.look_due(&service, &account(1), &h.clock).is_none() {
            h.clock.advance_millis(1_000);
            seconds += 1;
        }
        seconds
    };
    started(&h, &service, "job_loose", false);
    assert!(follower.look_due(&service, &account(1), &h.clock).is_none(), "nobody waits for a file of it");
    started(&h, &service, "job_1", true);
    assert_eq!(follower.look_due(&service, &account(1), &h.clock).unwrap().len(), 1);
    assert!(follower.look_due(&service, &account(2), &h.clock).is_none());
    assert_eq!(pause(&mut follower), 3);
    started(&h, &service, "job_2", true);
    assert_eq!(pause(&mut follower), 6);
    h.clock.advance_millis(60_000);
    assert_eq!(pause(&mut follower), 20);
}

#[test]
fn a_stop_does_not_wait_for_the_next_look_and_one_during_a_look_is_told_right_after_it() {
    let h = Harness::new(1);
    let (service, mut follower) = (CloudJobService::load(h.storage.as_ref()).unwrap(), TaskFollower::default());
    let wished = started(&h, &service, "job_1", false);
    let look = |follower: &TaskFollower| follower.look_due(&service, &account(1), &h.clock).map(|runs| runs.len());
    follower.looked(h.clock.monotonic(), &Heard::default());
    follower.stop_asked(wished.clone());
    assert!(follower.is_stop_asked(&wished) && look(&follower).is_none(), "it is told once it is on record");
    service.want_stop(&wished, &account(1), h.storage.as_ref()).unwrap();
    follower.stop_recorded(&wished);
    assert_eq!((look(&follower), follower.is_stop_asked(&wished)), (Some(1), false), "at once, ordered or not");

    follower.begun(Errand::Look);
    h.clock.advance_millis(60_000);
    assert_eq!(look(&follower), None, "one look at a time, however long it takes");
    follower.stop_recorded(&wished);
    follower.ended(Errand::Look);
    assert!(follower.looked(h.clock.monotonic(), &Heard::default()) && look(&follower).is_some());
    follower.begun(Errand::Look);
    follower.ended(Errand::Look);
    assert!(!follower.looked(h.clock.monotonic(), &Heard::default()), "that look took it along");
    assert_eq!(look(&follower), None);

    follower.stop_asked(wished.clone());
    follower.stop_lost(&wished);
    assert!(!follower.is_stop_asked(&wished), "the user may ask again");
    // One that ended before its wish came to the record is no failure.
    assert_eq!(service.want_stop(&job("job_gone"), &account(1), h.storage.as_ref()), Ok(()));
}

#[test]
fn of_the_files_and_of_the_images_one_is_fetched_at_a_time() {
    let h = Harness::new(1);
    let (service, mut follower) = (CloudJobService::load(h.storage.as_ref()).unwrap(), TaskFollower::default());
    for id in ["job_1", "job_2"] {
        let ended = started(&h, &service, id, true);
        h.transport.answer(status(id, "completed"));
        asks(|planner| service.query(&ended, planner, &h.ctx())).unwrap();
    }
    h.transport.answer(Ok(CloudAnswer::Body(b"{}".to_vec())));
    let folder = CanonicalDirectory::new("/work/notes").unwrap();
    let mut image = CloudToolCall::new(FirstPartyCloudTool::ImageGenerate, b"{}".to_vec());
    image.order = Some(TaskOrder { kind: None, folder, session: None });
    drop(asks(|planner| service.call(&image, crate::Hearer::Engine, planner, &h.ctx())).unwrap());

    let now = h.clock.monotonic();
    let files = |follower: &TaskFollower| follower.files_due(&service, &account(1), now).map(|due| due.job);
    let images = |follower: &TaskFollower| follower.image_due(&service, &account(1), now).is_some();
    assert_eq!((files(&follower), images(&follower)), (Some(job("job_1")), true));
    follower.begun(Errand::Files);
    assert_eq!((files(&follower), images(&follower)), (None, true), "each kind goes its own way");
    follower.begun(Errand::Image);
    assert!(!images(&follower));
    follower.ended(Errand::Files);
    follower.ended(Errand::Image);
    assert_eq!((files(&follower), images(&follower)), (Some(job("job_1")), true));
    assert!(follower.files_due(&service, &account(2), now).is_none());
}

#[test]
fn a_look_stops_what_is_to_end_and_asks_about_the_rest_except_what_the_cloud_does_not_know() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let ids = ["job_stop", "job_done", "job_gone", "job_silent"];
    let jobs = ids.map(|id| started(&h, &service, id, true));
    service.want_stop(&jobs[0], &account(1), h.storage.as_ref()).unwrap();
    h.transport.answer(status(ids[0], "cancelling"));
    h.transport.answer(status(ids[1], "completed"));
    h.transport.answer(Err(MutationFailure::definite(CloudFailure::NotFound)));
    h.transport
        .answer(Err(MutationFailure::Ambiguous { correlation_id: String::from("r"), cause: AmbiguousCause::Timeout }));
    let heard = asks(|planner| service.look(&service.runs(), planner, &h.ctx()));
    assert_eq!(heard.stops.iter().map(|(_, came)| came).collect::<Vec<_>>(), [&Stopping::Accepted]);
    assert_eq!(
        heard.ended.iter().map(|one| (&one.job, one.phase)).collect::<Vec<_>>(),
        [(&jobs[1], JobPhase::Completed)]
    );
    let left = |runs: Vec<PendingRun>| runs.iter().filter_map(|run| run.job().cloned()).collect::<Vec<_>>();
    assert_eq!(left(service.runs()), [&jobs[0], &jobs[2], &jobs[3]].map(Clone::clone));
    let asked = left(service.pollable(&account(1)));
    assert_eq!(asked, [jobs[0].clone(), jobs[3].clone()], "one that gave no answer is asked again");
    assert_eq!((h.transport.sent_on(CloudRoute::JobCancel), h.transport.sent_on(CloudRoute::JobStatus)), (1, 3));
}

#[test]
fn a_look_ends_with_the_account_it_was_for() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    for id in ["job_1", "job_2", "job_3"] {
        started(&h, &service, id, true);
    }
    let runs = service.runs();
    h.transport.switch_account_during_next_send();
    h.transport.answer(status("job_1", "completed"));
    let heard = asks(|planner| service.look(&runs, planner, &h.ctx()));
    assert!(heard.ended.is_empty() && heard.stops.is_empty());
    assert_eq!(h.transport.sent_on(CloudRoute::JobStatus), 1, "nothing of it is asked for whoever came");
    assert_eq!((service.runs().len(), h.account.current_epoch()), (3, epoch(2)));
}

#[test]
fn a_run_given_up_ends_its_jobs_once_and_other_accounts_keep_theirs() {
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let (first, second) = (started(&h, &service, "job_1", false), started(&h, &service, "job_2", false));
    let given_up = [first.clone(), job("job_never_seen")];
    assert_eq!(service.given_up(&account(1), &given_up), std::slice::from_ref(&first));
    assert!(service.given_up(&account(2), &given_up).is_empty());
    service.want_stop(&first, &account(1), h.storage.as_ref()).unwrap();
    assert!(service.given_up(&account(1), &given_up).is_empty(), "it has been said");
    assert_eq!(service.given_up(&account(1), std::slice::from_ref(&second)), std::slice::from_ref(&second));
    let waiting = |who: Option<u64>| service.waiting_for_others(who.map(account).as_ref());
    assert_eq!((waiting(Some(1)), waiting(Some(2)), waiting(None)), (0, 2, 2));
}

/// Asked about one task the cloud answers about another: neither of the two is changed by that, whoever asked.
#[test]
fn an_answer_about_another_task_is_none() {
    let about = |tool, id: &CloudJobId| CloudToolCall { job: Some(id.clone()), ..CloudToolCall::new(tool, Vec::new()) };
    let h = Harness::new(1);
    let service = CloudJobService::load(h.storage.as_ref()).unwrap();
    let (asked, other) = (started(&h, &service, "job_a", true), started(&h, &service, "job_b", true));
    let runs = service.runs();

    h.transport.answer(status("job_b", "completed"));
    let status_of = about(FirstPartyCloudTool::Status, &asked);
    let told = asks(|planner| service.call(&status_of, Hearer::Engine, planner, &h.ctx())).map(|answer| answer.outcome);
    assert_eq!((told, service.runs()), (Err(DomainError::ContractIncompatible), runs.clone()));

    h.transport.answer(status("job_a", "completed"));
    h.transport.answer(status("job_b", "running"));
    let heard = asks(|planner| service.look(&runs[1..], planner, &h.ctx()));
    assert_eq!((heard.ended, service.runs()), (Vec::new(), runs.clone()));
    let said = asks(|planner| service.query(&other, planner, &h.ctx())).unwrap();
    assert_eq!((said.job, said.phase), (other, JobPhase::Running));

    // Nobody knows by that whether the task ends: its own status says it.
    h.transport.answer(status("job_b", "cancelled"));
    h.transport.answer(status("job_a", "cancelled"));
    let stop = about(FirstPartyCloudTool::Cancel, &asked);
    asks(|planner| service.call(&stop, Hearer::Engine, planner, &h.ctx())).unwrap();
    assert_eq!(service.runs().iter().filter_map(PendingRun::job).collect::<Vec<_>>(), [&job("job_b")]);
}

/// An engine is told once of each task that is back, the next engine again, and none of what belongs to another account.
#[test]
fn an_engine_is_told_once_of_each_task_that_is_back_for_a_chat() {
    let h = Harness::new(1);
    let (service, mut follower) = (CloudJobService::load(h.storage.as_ref()).unwrap(), TaskFollower::default());
    let comes_back = |id: &str| {
        h.transport.answer(Ok(CloudAnswer::Accepted { job: job(id) }));
        let folder = CanonicalDirectory::new("/work/notes").unwrap();
        let session = Some(SessionId::new("ses_1").unwrap());
        let call = CloudToolCall {
            order: Some(TaskOrder { kind: None, folder, session }),
            ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, json!({ "kind": id }).to_string().into_bytes())
        };
        asks(|planner| service.dispatch(&call, planner, &h.ctx())).unwrap();
        let Ok(CloudAnswer::Body(ended)) = status(id, "completed") else { panic!("a status is a body") };
        service.record_status(&ended, &h.ctx()).unwrap();
        let now = h.clock.monotonic();
        service.attempted(&job(id), epoch(1), Attempt::Saved, now, h.account.as_ref(), h.storage.as_ref()).unwrap();
    };
    let mut told = |of: u64, generation: u64| -> Vec<String> {
        let back = follower.back(&service, &account(of), EngineGeneration::new(generation));
        back.into_iter().map(|back| back.job.as_str().to_owned()).collect()
    };
    comes_back("job_1");
    assert_eq!((told(2, 1), told(1, 1), told(1, 1)), (vec![], vec![String::from("job_1")], vec![]));
    comes_back("job_2");
    assert_eq!((told(1, 1), told(1, 1)), (vec![String::from("job_2")], vec![]));
    assert_eq!(told(1, 2), ["job_1", "job_2"], "the one before it may have gone without a word");
    service.returned(&job("job_1"), h.storage.as_ref());
    assert_eq!((told(1, 2), told(1, 3)), (vec![], vec![String::from("job_2")]));
}
