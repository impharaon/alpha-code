//! Tasks the cloud starts by itself.

use codepuppy_contracts::entities::{CloudJobId, CloudScheduleId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;

use super::{Harness, at, automation};
use crate::runner::{AutomationTask, CloudJobState, CloudPlace, CloudRun, DueWork, GONE, TaskEdit};
use crate::schedule::{CatchUpPolicy, OverlapPolicy, ScheduleSpec};
use crate::{AutomationService, DomainError};

const HOUR: u32 = 3_600_000;
const START: i64 = 1_797_814_800_000;

fn place(id: &str) -> CloudPlace {
    CloudPlace {
        schedule: CloudScheduleId::new(id).unwrap(),
        enabled: true,
        next_due: Some(at(START + 60_000)),
        stopped_by: None,
    }
}

fn run(job: &str, millis: i64, state: CloudJobState) -> CloudRun {
    CloudRun {
        job: CloudJobId::new(job).unwrap(),
        automation: automation("auto_1"),
        at: at(millis),
        state,
        project: None,
        files: Vec::new(),
        missing: 0,
        awaits_files: false,
    }
}

fn hourly_in_the_cloud(harness: &Harness) -> AutomationService {
    let mut service = AutomationService::load(&harness.storage).unwrap();
    let task = AutomationTask {
        id: automation("auto_1"),
        name: String::from("每小时整理"),
        prompt: String::from("整理"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        overlap: OverlapPolicy::default(),
        catch_up: CatchUpPolicy::default(),
        anchor: at(START),
        next_due: None,
        queued: None,
    };
    service.upsert_task(task, &harness.ctx()).unwrap();
    service.move_task(&automation("auto_1"), Some(place("sch_1")), &harness.ctx()).unwrap();
    service
}

/// It would run twice each time, and be paid for twice.
#[test]
fn what_the_cloud_starts_is_never_due_here() {
    let harness = Harness::at(START);
    let mut service = hourly_in_the_cloud(&harness);
    let id = automation("auto_1");
    let is_quiet = |service: &mut AutomationService| {
        assert_eq!(service.task(&id).unwrap().next_due, None);
        harness.clock.advance_millis(3 * HOUR);
        assert_eq!(service.due_at(harness.clock.now_utc(), &service_zone()), DueWork::Nothing);
        assert!(service.tick(&harness.ctx()).unwrap().started.is_empty());
    };
    is_quiet(&mut service);
    // Whatever else is changed about it.
    service.set_enabled(&id, false, &harness.ctx()).unwrap();
    service.set_enabled(&id, true, &harness.ctx()).unwrap();
    is_quiet(&mut service);
    service.set_paused(true, &harness.ctx()).unwrap();
    service.set_paused(false, &harness.ctx()).unwrap();
    is_quiet(&mut service);
    let daily = TaskEdit { schedule: Some(ScheduleSpec::cron("0 9 * * *").unwrap()), ..TaskEdit::default() };
    service.update_task(&id, daily, &harness.ctx()).unwrap();
    is_quiet(&mut service);
    let mut service = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(service.cloud_place(&id), Some(&place("sch_1")), "it is there after a restart");
    is_quiet(&mut service);
    // The user can start it here by hand all the same.
    service.run_now(&id, &harness.ctx()).unwrap();

    service.move_task(&id, None, &harness.ctx()).unwrap();
    assert!(service.task(&id).unwrap().next_due.is_some(), "it is started here again");
}

fn service_zone() -> crate::LocalZone {
    crate::LocalZone::default()
}

#[test]
fn a_task_that_cannot_be_moved_stays_where_it_was() {
    let harness = Harness::at(START);
    let mut service = hourly_in_the_cloud(&harness);
    harness.storage.fail_next_write(MutationFailure::definite(StorageFailure::StorageFull));
    assert!(service.move_task(&automation("auto_1"), None, &harness.ctx()).is_err());
    assert_eq!(service.cloud_place(&automation("auto_1")), Some(&place("sch_1")));
    assert_eq!(service.task(&automation("auto_1")).unwrap().next_due, None);
    let unknown = service.move_task(&automation("auto_2"), None, &harness.ctx());
    assert_eq!(unknown, Err(DomainError::UnknownAutomation));
}

#[test]
fn a_schedule_the_cloud_stopped_or_lost_says_so() {
    let harness = Harness::at(START);
    let mut service = hourly_in_the_cloud(&harness);
    let id = automation("auto_1");
    assert!(!service.cloud_has(&[place("sch_2"), place("sch_1")], &harness.ctx()), "nothing is new");
    let stopped =
        CloudPlace { enabled: false, stopped_by: Some(String::from("consecutive_failures")), ..place("sch_1") };
    assert!(service.cloud_has(std::slice::from_ref(&stopped), &harness.ctx()));
    assert_eq!(service.cloud_place(&id), Some(&stopped));
    assert!(service.cloud_has(&[place("sch_2")], &harness.ctx()));
    let gone = service.cloud_place(&id).unwrap();
    assert_eq!((gone.enabled, gone.stopped_by.as_deref(), gone.next_due), (false, Some(GONE), None));
}

#[test]
fn the_runs_of_the_cloud_are_kept_once_and_asked_for_until_they_end() {
    let harness = Harness::at(START);
    let mut service = hourly_in_the_cloud(&harness);
    let id = automation("auto_1");
    let now = harness.clock.now_utc();
    let week = UtcTimestamp::from_epoch_millis(now.epoch_millis() - 7 * 24 * 3_600_000);
    assert_eq!(service.cloud_runs_since(now), week, "nothing is known yet");
    let (first, second) =
        (run("job_1", START, CloudJobState::Completed), run("job_2", START + 1, CloudJobState::Running));
    let of_nobody = CloudRun { automation: automation("auto_gone"), ..run("job_3", START, CloudJobState::Completed) };
    service.record_cloud_runs(vec![second.clone(), first.clone(), of_nobody], &harness.ctx()).unwrap();
    assert_eq!(service.cloud_history(&id).collect::<Vec<_>>(), [&first, &second]);
    assert_eq!(service.cloud_runs_since(now), at(START + 1), "that one goes on");

    // One whose files are not here yet is asked for again, for as long as the cloud may still have them.
    let ended = CloudRun { awaits_files: true, ..run("job_2", START + 1, CloudJobState::Completed) };
    service.record_cloud_runs(vec![run("job_4", START + 2, CloudJobState::Failed), ended], &harness.ctx()).unwrap();
    assert_eq!(service.cloud_runs_since(now), at(START + 1));
    let later = at(START + 1 + 7 * 24 * 3_600_000 + 1);
    assert_eq!(service.cloud_runs_since(later), at(START + 2), "it does not hold up the later ones for ever");

    // One that ended stays as it ended.
    let late = run("job_1", START, CloudJobState::Running);
    let done = CloudRun {
        files: vec![String::from(".codepuppy/runs/job_2/report.md")],
        ..run("job_2", START + 1, CloudJobState::Completed)
    };
    service.record_cloud_runs(vec![late, done.clone()], &harness.ctx()).unwrap();
    let service_again = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(service_again.cloud_history(&id).take(2).collect::<Vec<_>>(), [&first, &done]);
    assert_eq!(service_again.cloud_run(&done.job), Some(&done));

    service.delete_task(&id, &harness.ctx()).unwrap();
    assert_eq!(service.cloud_run(&done.job), None);
}
