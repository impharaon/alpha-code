//! Tasks the cloud starts by itself.

use codepuppy_contracts::entities::{AccountEpoch, AccountId, AutomationId, CloudJobId, CloudScheduleId, RequestId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;

use super::{Harness, at, automation};
use crate::runner::{
    AutomationTask, BeginCloudWish, ChangeHeard, ChangeQueue, CloudJobState, CloudOwner, CloudPass, CloudPlace,
    CloudRun, CloudTurn, CloudWish, CloudWishAnswer, CreatedOrphan, DueWork, GONE, RunPhase, SettledCloudWish,
    TaskEdit,
};
use crate::schedule::{CatchUpPolicy, ScheduleSpec};
use crate::{AutomationService, DomainError, TaskSettingChange};

const HOUR: u32 = 3_600_000;
const START: i64 = 1_797_814_800_000;

fn account(id: &str) -> AccountId {
    AccountId::new(id).unwrap()
}

fn owner() -> CloudOwner {
    CloudOwner { account: account("acct_a"), name: String::from("a@example.test") }
}

fn place(id: &str) -> CloudPlace {
    CloudPlace {
        schedule: CloudScheduleId::new(id).unwrap(),
        owner: owner(),
        enabled: true,
        next_due: Some(at(START + 60_000)),
        stopped_by: None,
        was_due: false,
        wish: None,
    }
}

fn run(job: &str, millis: i64, state: CloudJobState) -> CloudRun {
    CloudRun {
        job: CloudJobId::new(job).unwrap(),
        automation: automation("auto_1"),
        owner: owner(),
        at: at(millis),
        state,
        project: None,
        answer: None,
        files: Vec::new(),
        missing: 0,
        pending_files: 0,
        awaits_files: false,
        awaits_folder: false,
        files_listed: false,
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
        catch_up: CatchUpPolicy::default(),
        anchor: at(START),
        next_due: None,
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
        assert_eq!(service.due_at(&harness.clock, &service_zone()), DueWork::Nothing);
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
    assert!(
        !service.cloud_has(&account("acct_a"), &[place("sch_2"), place("sch_1")], &harness.ctx()),
        "nothing is new"
    );
    let stopped =
        CloudPlace { enabled: false, stopped_by: Some(String::from("consecutive_failures")), ..place("sch_1") };
    assert!(service.cloud_has(&account("acct_a"), std::slice::from_ref(&stopped), &harness.ctx()));
    assert_eq!(service.cloud_place(&id), Some(&stopped));
    assert!(service.cloud_has(&account("acct_a"), &[place("sch_2")], &harness.ctx()));
    let gone = service.cloud_place(&id).unwrap();
    assert_eq!((gone.enabled, gone.stopped_by.as_deref(), gone.next_due), (false, Some(GONE), None));
}

/// To another account the cloud says that there is no such schedule, which is no end of it.
#[test]
fn only_the_account_of_a_schedule_changes_it_or_says_what_became_of_it() {
    let harness = Harness::at(START);
    let mut service = hourly_in_the_cloud(&harness);
    let (id, other) = (automation("auto_1"), account("acct_b"));
    assert!(!service.cloud_has(&other, &[], &harness.ctx()));
    let refused = Err(DomainError::OfAnotherAccount(String::from("a@example.test")));
    for nobody_of_it in [Some(&other), None] {
        assert_eq!(service.cloud_place_for(&id, nobody_of_it), refused);
        let stays = Some(String::from("a@example.test"));
        assert_eq!(service.turns_in_cloud(true, nobody_of_it), (Vec::new(), stays));
    }
    assert_eq!((service.in_cloud_of(&other).count(), service.in_cloud_of(&account("acct_a")).count()), (0, 1));
    let turn = CloudTurn { id: id.clone(), schedule: CloudScheduleId::new("sch_1").unwrap(), on: false };
    assert_eq!(service.turns_in_cloud(true, Some(&account("acct_a"))), (vec![turn], None));
    // Whatever was paused here, it goes on there.
    service.set_paused(true, &harness.ctx()).unwrap();
    assert!(!service.summary().task(&id).unwrap().is_paused);

    // What ran for one of them says nothing about how far back the other one has to look.
    let ran = run("job_1", START - 1, CloudJobState::Completed);
    service.record_cloud_runs(vec![ran], &harness.ctx()).unwrap();
    let week = at(START - 7 * 24 * 3_600_000);
    assert_eq!(service.cloud_runs_since(&other, at(START)), week);
    assert_eq!(service.cloud_runs_since(&account("acct_a"), at(START)), at(START - 1));

    // Once its account heard that it is gone there is nothing left to protect.
    assert!(service.cloud_has(&account("acct_a"), &[], &harness.ctx()));
    assert!(service.cloud_place_for(&id, Some(&other)).unwrap().is_some_and(CloudPlace::is_gone));
}

/// A time that was due is asked about until the cloud answers, whatever else is heard of the schedule meanwhile.
#[test]
fn what_the_cloud_passed_over_is_asked_for_once_it_was_due_and_kept_once() {
    let harness = Harness::at(START);
    let mut service = hourly_in_the_cloud(&harness);
    let (id, account) = (automation("auto_1"), account("acct_a"));
    let is_asked_about =
        |service: &AutomationService| service.cloud_place(&id).unwrap().was_due_by(harness.clock.now_utc());
    assert!(!is_asked_about(&service), "it was never due");
    harness.clock.advance_millis(60_000);
    assert!(is_asked_about(&service));
    // It was switched off since, and the cloud names no next time.
    let off = CloudPlace { enabled: false, next_due: None, ..place("sch_1") };
    service.move_task(&id, Some(off.clone()), &harness.ctx()).unwrap();
    service.cloud_has(&account, std::slice::from_ref(&off), &harness.ctx());
    assert!(is_asked_about(&service));

    let pass = |millis: i64, reason: &str| CloudPass { at: at(millis), reason: reason.to_owned() };
    let (first, second) = (pass(START + 60_000, "skipped_quota"), pass(START + 70_000, "skipped_overlap"));
    for heard in [vec![first.clone()], vec![second.clone(), first.clone()]] {
        service.record_cloud_passes(vec![(id.clone(), heard)], &harness.ctx()).unwrap();
        assert!(!is_asked_about(&service));
    }
    let mut service = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(service.cloud_passes(&id), [first, second]);
    let many = (0..150).map(|minute| pass(START + 100_000 + minute, "skipped_quota")).collect();
    service.record_cloud_passes(vec![(id.clone(), many)], &harness.ctx()).unwrap();
    assert_eq!((service.cloud_passes(&id).len(), service.cloud_passes(&id)[99].at), (100, at(START + 100_149)));
}

/// What `acct_a` changes, as far as this computer carries it out.
fn begin(service: &mut AutomationService, wish: CloudWish, harness: &Harness) -> BeginCloudWish {
    let acct = account("acct_a");
    harness.engine.set_account(Some(acct.clone()));
    let id = service.accept_change(wish, Some(acct), &harness.ctx()).unwrap();
    service.begin_change(&id, Some(owner()), true, &harness.ctx()).unwrap()
}

fn moves(id: &AutomationId) -> CloudWish {
    CloudWish::Save { id: id.clone(), change: TaskSettingChange::InCloud(true) }
}

/// The cloud answers to the change that was made last, and whoever made it is there to hear of it.
fn settle(
    service: &mut AutomationService,
    answer: CloudWishAnswer,
    is_current: bool,
    harness: &Harness,
) -> (Result<SettledCloudWish, DomainError>, Option<CreatedOrphan>) {
    let last = service.accepted_changes().last().map(|change| change.id.clone());
    let id = last.unwrap_or_else(|| RequestId::new("request_over").unwrap());
    let heard = ChangeHeard { is_current, is_told: true, is_refused: false };
    service.settle_change(&id, Some(answer), heard, &harness.ctx())
}

#[test]
fn the_runs_of_the_cloud_are_kept_once_and_asked_for_until_they_end() {
    let harness = Harness::at(START);
    let mut service = hourly_in_the_cloud(&harness);
    let id = automation("auto_1");
    let now = harness.clock.now_utc();
    let week = UtcTimestamp::from_epoch_millis(now.epoch_millis() - 7 * 24 * 3_600_000);
    assert_eq!(service.cloud_runs_since(&account("acct_a"), now), week, "nothing is known yet");
    let (first, second) =
        (run("job_1", START, CloudJobState::Completed), run("job_2", START + 1, CloudJobState::Running));
    let of_nobody = CloudRun { automation: automation("auto_gone"), ..run("job_3", START, CloudJobState::Completed) };
    service.record_cloud_runs(vec![second.clone(), first.clone(), of_nobody], &harness.ctx()).unwrap();
    assert_eq!(service.cloud_history(&id).collect::<Vec<_>>(), [&first, &second]);
    assert_eq!(service.cloud_runs_since(&account("acct_a"), now), at(START + 1), "that one goes on");

    // One whose files are not here yet is asked for again and never passed over, however much time or history follows.
    let ended = CloudRun { awaits_files: true, ..run("job_2", START + 1, CloudJobState::Completed) };
    service.record_cloud_runs(vec![run("job_4", START + 2, CloudJobState::Failed), ended], &harness.ctx()).unwrap();
    assert_eq!(service.cloud_runs_since(&account("acct_a"), now), at(START + 1));
    let later = at(START + 1 + 7 * 24 * 3_600_000 + 1);
    assert_eq!(
        service.cloud_runs_since(&account("acct_a"), later),
        at(START + 1),
        "cloud_runs_since never passes an unsettled run waiting for its files or folder"
    );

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

    // Its files are had by the account it ran for, wherever its task is by now.
    let other = CloudOwner { account: account("acct_b"), name: String::from("b@example.test") };
    service.move_task(&id, Some(CloudPlace { owner: other.clone(), ..place("sch_2") }), &harness.ctx()).unwrap();
    assert_eq!(service.cloud_run_for(&done.job, Some(&owner().account)), Ok(&done));
    for asker in [Some(&other.account), None] {
        let refused = DomainError::FilesOfAnotherAccount(String::from("a@example.test"));
        assert_eq!(service.cloud_run_for(&done.job, asker), Err(refused));
    }
    assert_eq!(
        (service.cloud_runs_of(&other.account).count(), service.cloud_runs_since(&other.account, now)),
        (0, week)
    );

    service.delete_task(&id, &harness.ctx()).unwrap();
    assert_eq!(service.cloud_run(&done.job), None);
}

#[test]
fn cloud_wish_lifecycle_persists_creation_classifies_unheard_and_stale_epoch_and_queries_runs() {
    use crate::runner::{CloudCreateReply, OpenCloudWishAction, TaskOptions};

    let harness = Harness::at(START);
    let mut service = AutomationService::load(&harness.storage).unwrap();
    let id = automation("auto_make");
    let task = AutomationTask {
        id: id.clone(),
        name: String::from("每日早报"),
        prompt: String::from("总结"),
        enabled: true,
        schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
        catch_up: CatchUpPolicy::default(),
        anchor: at(START),
        next_due: None,
    };
    let wish = CloudWish::Make { task: Box::new(task), project: None, options: TaskOptions::default(), in_cloud: true };

    // 1. begin_cloud_wish persists PendingCloudSchedule BEFORE POST leaves; Unclear keeps it, CertainlyNotMade clears it.
    let BeginCloudWish::Open(open) = begin(&mut service, wish.clone(), &harness) else {
        panic!("expected Open");
    };
    assert_eq!(AutomationService::load(&harness.storage).unwrap().pending_cloud_schedules().len(), 1);
    let OpenCloudWishAction::CreateSchedule { attempt: attempt_1, on, purpose, .. } = open.action else {
        panic!("expected CreateSchedule")
    };
    assert!(on);

    let (res, orphan) = settle(
        &mut service,
        CloudWishAnswer::Created {
            attempt: attempt_1.clone(),
            account: account("acct_a"),
            id: id.clone(),
            purpose: purpose.clone(),
            reply: CloudCreateReply::Unclear,
        },
        true,
        &harness,
    );
    assert!(res.is_ok() && orphan.is_none());
    assert_eq!(
        AutomationService::load(&harness.storage).unwrap().pending_cloud_schedules().len(),
        1,
        "Unclear reply keeps pending entry on disk"
    );

    let (res, _) = settle(
        &mut service,
        CloudWishAnswer::Created {
            attempt: attempt_1,
            account: account("acct_a"),
            id: id.clone(),
            purpose: purpose.clone(),
            reply: CloudCreateReply::CertainlyNotMade,
        },
        true,
        &harness,
    );
    assert!(res.is_ok());
    assert_eq!(
        AutomationService::load(&harness.storage).unwrap().pending_cloud_schedules(),
        &[],
        "definite refusal clears pending entry on disk"
    );

    // 2. Made arriving under stale epoch (`is_current: false`) records schedule id on pending entry instead of attaching.
    let BeginCloudWish::Open(open_2) = begin(&mut service, wish, &harness) else {
        panic!("expected Open");
    };
    let OpenCloudWishAction::CreateSchedule { attempt: attempt_2, .. } = open_2.action else {
        panic!("expected CreateSchedule");
    };
    let (res, orphan) = settle(
        &mut service,
        CloudWishAnswer::Created {
            attempt: attempt_2.clone(),
            account: account("acct_a"),
            id: id.clone(),
            purpose: purpose.clone(),
            reply: CloudCreateReply::Made(Box::new(place("sch_9"))),
        },
        false,
        &harness,
    );
    assert!(res.unwrap().stale_epoch && orphan.is_none() && service.task(&id).is_none());
    assert_eq!(
        AutomationService::load(&harness.storage).unwrap().pending_cloud_schedules()[0].schedule,
        Some(CloudScheduleId::new("sch_9").unwrap())
    );

    // 3. Made arriving under current epoch when storage fails returns CreatedOrphan for immediate teardown.
    harness.storage.fail_next_write(MutationFailure::definite(StorageFailure::StorageFull));
    let (res, orphan) = settle(
        &mut service,
        CloudWishAnswer::Created {
            attempt: attempt_2.clone(),
            account: account("acct_a"),
            id: id.clone(),
            purpose,
            reply: CloudCreateReply::Made(Box::new(place("sch_10"))),
        },
        true,
        &harness,
    );
    assert!(res.is_err());
    assert_eq!(
        orphan,
        Some(CreatedOrphan {
            attempt: attempt_2,
            account: account("acct_a"),
            automation: id,
            schedule: CloudScheduleId::new("sch_10").unwrap(),
        })
    );

    // 4. CloudRun::with_queried_state maps 404 -> Gone, transient -> kept, terminal -> never regresses.
    let active = run("job_q", START, CloudJobState::Running);
    assert_eq!(active.clone().with_queried_state(Err(false)).state, CloudJobState::Running);
    let gone = active.with_queried_state(Err(true));
    assert!(gone.state == CloudJobState::Gone && gone.is_settled(), "{gone:?}");
    let ended = run("job_done", START, CloudJobState::Completed);
    assert_eq!(ended.with_queried_state(Ok(CloudJobState::Running)).state, CloudJobState::Completed);
}

#[test]
fn d_2_pause_all_preserves_open_remove_and_bring_home_wishes() {
    use crate::runner::{CloudTaskWish, OpenCloudWishAction};

    let harness = Harness::at(START);
    let acct = account("acct_a");
    let mut service = AutomationService::load(&harness.storage).unwrap();
    let rem_id = automation("auto_rem");
    let home_id = automation("auto_home");
    let keep_id = automation("auto_keep");
    for (id, sch) in [(&rem_id, "sch_rem"), (&home_id, "sch_home"), (&keep_id, "sch_keep")] {
        let mut task = AutomationTask {
            id: id.clone(),
            name: id.as_str().to_owned(),
            prompt: String::from("p"),
            enabled: true,
            schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
            catch_up: CatchUpPolicy::default(),
            anchor: at(START),
            next_due: None,
        };
        task.next_due = None;
        service.add_in_cloud(task, None, crate::TaskOptions::default(), place(sch), &harness.ctx()).unwrap();
    }
    let active_job = CloudJobId::new("job_stopping").unwrap();
    service
        .record_cloud_runs(
            vec![CloudRun {
                automation: rem_id.clone(),
                state: CloudJobState::Cancelling,
                ..run("job_stopping", START, CloudJobState::Cancelling)
            }],
            &harness.ctx(),
        )
        .unwrap();
    service.begin_remove_wish(&rem_id, owner(), Some(&acct), &harness.ctx()).unwrap();
    service.begin_bring_home_wish(&home_id, owner(), Some(&acct), &harness.ctx()).unwrap();

    // PauseAll must exclude tasks with open Remove/BringHome wishes from `turns`, and settling PauseAll
    // (or updating a place via `move_task`) must never wipe an open wish on that schedule.
    let BeginCloudWish::Open(open) = begin(&mut service, CloudWish::PauseAll(true), &harness) else {
        panic!("expected Open PauseAll");
    };
    let OpenCloudWishAction::PauseAll { turns, .. } = open.action else { panic!("expected PauseAll") };
    let turned_ids: Vec<_> = turns.iter().map(|t| t.id.clone()).collect();
    let (res, _) = settle(
        &mut service,
        CloudWishAnswer::PauseAll {
            account: acct.clone(),
            paused: true,
            places: vec![
                (rem_id.clone(), CloudPlace { enabled: false, ..place("sch_rem") }),
                (home_id.clone(), CloudPlace { enabled: false, ..place("sch_home") }),
                (keep_id.clone(), CloudPlace { enabled: false, ..place("sch_keep") }),
            ],
            settled: Some((true, true)),
            elsewhere: None,
        },
        true,
        &harness,
    );
    res.unwrap();

    assert_eq!(
        (
            turned_ids,
            service.cloud_place(&rem_id).and_then(|p| p.wish.clone()),
            service.cloud_place(&home_id).and_then(|p| p.wish.clone()),
        ),
        (vec![keep_id], Some(CloudTaskWish::Remove { jobs: vec![active_job] }), Some(CloudTaskWish::BringHome),)
    );
}

#[test]
fn f_1_moving_plan_to_cloud_holds_local_execution_across_restart_and_applies_missed_policy_on_refusal() {
    use crate::runner::{CloudCreateReply, CreatedSchedulePurpose};

    // 2026-12-28 08:59:55 UTC+8 -> due at 09:00:00 UTC+8 (+5_000 ms).
    const T_0859_55: i64 = 1_798_419_595_000;
    let harness = Harness::at(T_0859_55);
    let acct = account("acct_a");
    harness.engine.set_account(Some(acct.clone()));
    let mut service = AutomationService::load(&harness.storage).unwrap();
    let moved_id = automation("auto_moved");
    let skip_refused_id = automation("auto_skip_refused");
    let catch_refused_id = automation("auto_catch_refused");
    for (id, policy) in [
        (&moved_id, CatchUpPolicy::RunOnceOnWake),
        (&skip_refused_id, CatchUpPolicy::SkipMissed),
        (&catch_refused_id, CatchUpPolicy::RunOnceOnWake),
    ] {
        service
            .upsert_task(
                AutomationTask {
                    id: id.clone(),
                    name: id.as_str().to_owned(),
                    prompt: String::from("daily"),
                    enabled: true,
                    schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
                    catch_up: policy,
                    anchor: at(T_0859_55),
                    next_due: None,
                },
                &harness.ctx(),
            )
            .unwrap();
    }

    // Begin moving all three to the cloud at 08:59:55 (before 09:00:00).
    let mut attempts = Vec::new();
    for id in [&moved_id, &skip_refused_id, &catch_refused_id] {
        let crate::BeginCloudWish::Open(open) = begin(&mut service, moves(id), &harness) else {
            panic!("expected Open");
        };
        let crate::OpenCloudWishAction::CreateSchedule { attempt, .. } = open.action else {
            panic!("expected CreateSchedule");
        };
        attempts.push(attempt);
    }

    // Reload from disk (proving restart persistence) and advance to 09:03:00 (past 09:00 + 2-min grace)
    // while all three move wishes are still open/unknown: this machine must start NOTHING!
    let mut reloaded = AutomationService::load(&harness.storage).unwrap();
    harness.clock.advance_millis(185_000);
    let due_while_moving = reloaded.due_at_for(&harness.clock, &harness.zone, Some(&acct));
    let tick_while_moving = reloaded.tick(&harness.ctx()).unwrap();
    assert_eq!(
        (due_while_moving, tick_while_moving.started.len(), harness.engine.execution_count()),
        (DueWork::Nothing, 0, 0)
    );

    // `moved_id` succeeds in cloud -> attached in cloud, 0 local runs.
    let (res, _) = settle(
        &mut reloaded,
        CloudWishAnswer::Created {
            attempt: attempts[0].clone(),
            account: acct.clone(),
            id: moved_id.clone(),
            purpose: CreatedSchedulePurpose::MoveToCloud,
            reply: CloudCreateReply::Made(Box::new(place("sch_moved"))),
        },
        true,
        &harness,
    );
    res.unwrap();

    // `skip_refused_id` and `catch_refused_id` are definitely refused -> local execution resumes and
    // applies each plan's missed-time CatchUpPolicy (`SkipMissed` skips 09:00; `RunOnceOnWake` catches up once).
    for (id, attempt) in [(&skip_refused_id, &attempts[1]), (&catch_refused_id, &attempts[2])] {
        let (res, _) = settle(
            &mut reloaded,
            CloudWishAnswer::Created {
                attempt: attempt.clone(),
                account: acct.clone(),
                id: id.clone(),
                purpose: CreatedSchedulePurpose::MoveToCloud,
                reply: CloudCreateReply::CertainlyNotMade,
            },
            true,
            &harness,
        );
        res.unwrap();
    }
    let after_refusal = reloaded.tick(&harness.ctx()).unwrap();
    assert_eq!(
        (
            after_refusal.skipped_missed,
            reloaded.history(&moved_id).len(),
            reloaded.history(&skip_refused_id).len(),
            reloaded.history(&catch_refused_id).len(),
            reloaded.history(&catch_refused_id).first().map(|r| r.catch_up),
        ),
        (1, 0, 0, 1, Some(true))
    );
}

#[test]
fn plan_5_orphan_teardown_settles_due_slot_atomically_and_marks_unknown_as_served() {
    use crate::{Ran, RunState};

    let harness = Harness::at(START);
    let served_id = automation("auto_served_domain");
    let unknown_id = automation("auto_unknown_domain");
    let mut service = AutomationService::load(&harness.storage).unwrap();
    let mut move_attempts = Vec::new();
    for id in [&served_id, &unknown_id] {
        service
            .upsert_task(
                AutomationTask {
                    id: id.clone(),
                    name: id.as_str().to_owned(),
                    prompt: String::from("daily"),
                    enabled: true,
                    schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
                    catch_up: CatchUpPolicy::RunOnceOnWake,
                    anchor: at(START),
                    next_due: None,
                },
                &harness.ctx(),
            )
            .unwrap();
        let BeginCloudWish::Open(open) = begin(&mut service, moves(id), &harness) else {
            panic!("expected Open");
        };
        let crate::OpenCloudWishAction::CreateSchedule { attempt, .. } = open.action else {
            panic!("expected CreateSchedule");
        };
        move_attempts.push(attempt);
    }

    // Cross the task's actual scheduled `next_due` slot (`START` is 09:00 +08:00 -> next 09:00 is `START + 24h`).
    let slot_0900 = service.task(&served_id).unwrap().next_due.unwrap();
    harness.clock.advance_millis(25 * HOUR);
    service
        .record_cloud_runs(
            vec![CloudRun::queued(served_id.clone(), owner(), None, CloudJobId::new("job_served").unwrap(), slot_0900)],
            &harness.ctx(),
        )
        .unwrap();

    // Ending both open moves settles the 09:00 slot in the same commit; unknown counts as served (`Skipped` pass).
    service.apply_orphan_outcome(&move_attempts[0], None, &harness.ctx()).unwrap();
    service.apply_orphan_outcome(&move_attempts[1], None, &harness.ctx()).unwrap();

    let mut reloaded = AutomationService::load(&harness.storage).unwrap();
    let tick = reloaded.tick(&harness.ctx()).unwrap();
    let unknown_runs = reloaded.runs_of(&unknown_id);
    assert_eq!(
        (
            tick.started.len(),
            reloaded.runs_of(&served_id).len(),
            matches!(unknown_runs.as_slice(), [Ran::Passed(_)]),
            unknown_runs.first().map(|r| r.state()),
        ),
        (0, 1, true, Some(RunState::Skipped))
    );
}

#[test]
fn plan_6_pause_all_while_wish_open_always_sends_and_keeps_wish_on_disk() {
    use crate::{OpenCloudWishAction, TaskOptions};

    let acct = account("acct_a");
    let harness = Harness::at(START);
    let cloud_id = automation("auto_cloud_p6");
    let mut service = AutomationService::load(&harness.storage).unwrap();
    service
        .add_in_cloud(
            AutomationTask {
                id: cloud_id,
                name: String::from("Cloud Plan"),
                prompt: String::from("check"),
                enabled: true,
                schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
                catch_up: CatchUpPolicy::SkipMissed,
                anchor: at(START),
                next_due: None,
            },
            None,
            TaskOptions::default(),
            place("sch_p6"),
            &harness.ctx(),
        )
        .unwrap();

    // 1. PauseAll(true) is owed to the account while local `place.enabled` is still `true` (answer lost).
    let begun_pause = begin(&mut service, CloudWish::PauseAll(true), &harness);
    assert!(matches!(begun_pause, BeginCloudWish::Open(_)));
    assert_eq!(service.pause_wish_of(&acct), Some(true));

    // 2. Reversing with PauseAll(false) while that is owed MUST still send `on: true` and persist the resume.
    let begun_resume = begin(&mut service, CloudWish::PauseAll(false), &harness);
    let turns = match begun_resume {
        BeginCloudWish::Open(open) => match open.action {
            OpenCloudWishAction::PauseAll { paused: false, turns } => turns,
            other => panic!("unexpected action: {other:?}"),
        },
        other => panic!("expected OpenCloudWish, got {other:?}"),
    };
    let reloaded = AutomationService::load(&harness.storage).unwrap();
    assert_eq!((turns.len(), turns[0].on, reloaded.pause_wish_of(&acct)), (1, true, Some(false)));
}

#[test]
fn walk_every_order_up_to_five_acts_never_pays_twice_or_loses_paid_result() {
    use crate::{CloudCreateReply, CloudLookUpdate, InFlightCloudWishes, OpenCloudWishAction, TaskOptions};

    #[derive(Clone, Copy, Debug)]
    enum Act {
        Move,
        LoseAnswer,
        Retry,
        Disable,
        Pause,
        Restart,
        ClockSetBack,
    }
    const ACTS: [Act; 7] =
        [Act::Move, Act::LoseAnswer, Act::Retry, Act::Disable, Act::Pause, Act::Restart, Act::ClockSetBack];

    const SLOT_0900_MS: i64 = START + 24 * (HOUR as i64);
    let t_0859_50 = SLOT_0900_MS - 10_000;
    let slot_0900 = at(SLOT_0900_MS);
    let slot_0905 = at(SLOT_0900_MS + 300_000);
    let acct = account("acct_a");
    let cloud_owner = owner();
    let plan_id = automation("auto_walk");
    let other_id = automation("auto_other");
    let sch_id = CloudScheduleId::new("sch_walk").unwrap();
    let paid_job = CloudJobId::new("job_paid_0900").unwrap();

    #[derive(Clone)]
    struct CloudSim {
        cloud_now_ms: i64,
        schedule_enabled: Option<bool>,
        next_fire_ms: Option<i64>,
        delayed_commit: Option<(bool, i64)>,
        fired_0900: bool,
    }

    impl CloudSim {
        fn cron_next(at_ms: i64) -> i64 {
            if at_ms < SLOT_0900_MS { SLOT_0900_MS } else { SLOT_0900_MS + 86_400_000 }
        }

        fn set_schedule(&mut self, on: bool, at_ms: i64) {
            self.schedule_enabled = Some(on);
            self.next_fire_ms = on.then(|| Self::cron_next(at_ms));
        }

        fn delete_schedule(&mut self) {
            self.schedule_enabled = None;
            self.next_fire_ms = None;
            self.delayed_commit = None;
        }

        fn commit_delayed(&mut self) {
            if let Some((on, posted_ms)) = self.delayed_commit.take()
                && self.schedule_enabled.is_none()
            {
                self.set_schedule(on, posted_ms);
            }
        }

        fn maybe_fire(&mut self) {
            if self.cloud_now_ms >= SLOT_0900_MS {
                self.commit_delayed();
            }
            if let Some(fire_ms) = self.next_fire_ms
                && self.cloud_now_ms >= fire_ms
                && self.schedule_enabled == Some(true)
            {
                if fire_ms == SLOT_0900_MS {
                    self.fired_0900 = true;
                }
                self.next_fire_ms = Some(fire_ms + 86_400_000);
            }
        }
    }

    #[derive(Clone)]
    struct WalkState {
        disk: Vec<u8>,
        service: AutomationService,
        local_now_ms: i64,
        next_req: u64,
        cloud: CloudSim,
    }

    // Build initial persisted baseline once at 08:59:50 with a settled run of another task at 09:05:00.
    let init = {
        let harness = Harness::at(t_0859_50);
        harness.engine.set_account(Some(acct.clone()));
        let mut service = AutomationService::load(&harness.storage).unwrap();
        service
            .add_in_cloud(
                AutomationTask {
                    id: other_id.clone(),
                    name: String::from("Other"),
                    prompt: String::from("other"),
                    enabled: true,
                    schedule: ScheduleSpec::cron("5 9 * * *").unwrap(),
                    catch_up: CatchUpPolicy::SkipMissed,
                    anchor: at(START),
                    next_due: None,
                },
                None,
                TaskOptions::default(),
                place("sch_other"),
                &harness.ctx(),
            )
            .unwrap();
        service
            .record_cloud_runs(
                vec![
                    CloudRun::queued(
                        other_id,
                        cloud_owner.clone(),
                        None,
                        CloudJobId::new("job_other_905").unwrap(),
                        slot_0905,
                    )
                    .with_completed_answer(Some(String::from("other")), None),
                ],
                &harness.ctx(),
            )
            .unwrap();
        service
            .upsert_task(
                AutomationTask {
                    id: plan_id.clone(),
                    name: String::from("Walk Plan"),
                    prompt: String::from("walk"),
                    enabled: true,
                    schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
                    catch_up: CatchUpPolicy::RunOnceOnWake,
                    anchor: at(START),
                    next_due: None,
                },
                &harness.ctx(),
            )
            .unwrap();
        assert_eq!(service.task(&plan_id).unwrap().next_due, Some(slot_0900));
        WalkState {
            disk: harness.storage.get().unwrap(),
            service,
            local_now_ms: t_0859_50,
            next_req: 10,
            cloud: CloudSim {
                cloud_now_ms: t_0859_50,
                schedule_enabled: None,
                next_fire_ms: None,
                delayed_commit: None,
                fired_0900: false,
            },
        }
    };

    let make_place = |enabled: bool, cloud_now_ms: i64| {
        let next_due =
            enabled.then(|| if cloud_now_ms < SLOT_0900_MS { at(SLOT_0900_MS) } else { at(SLOT_0900_MS + 86_400_000) });
        CloudPlace::of_remote(sch_id.clone(), cloud_owner.clone(), enabled, next_due, None)
    };

    let apply_act = |st: &mut WalkState, act: Act, step: usize| {
        let harness = Harness::at(st.local_now_ms);
        for _ in 0..st.next_req {
            let _ = codepuppy_contracts::ports::IdMintPort::mint_request_id(&harness.ids);
        }
        st.next_req += 4;
        harness.engine.set_account(Some(acct.clone()));
        harness.storage.put(&st.disk);

        match act {
            Act::Move => {
                if st.service.cloud_place(&plan_id).is_none()
                    && let BeginCloudWish::Open(open) = begin(&mut st.service, moves(&plan_id), &harness)
                {
                    let OpenCloudWishAction::CreateSchedule { attempt, on, purpose, .. } = open.action else {
                        unreachable!()
                    };
                    st.cloud.delayed_commit = None;
                    st.cloud.set_schedule(on, st.cloud.cloud_now_ms);
                    st.cloud.maybe_fire();
                    let (res, _) = settle(
                        &mut st.service,
                        CloudWishAnswer::Created {
                            attempt,
                            account: acct.clone(),
                            id: plan_id.clone(),
                            purpose,
                            reply: CloudCreateReply::Made(Box::new(make_place(on, st.cloud.cloud_now_ms))),
                        },
                        true,
                        &harness,
                    );
                    res.unwrap();
                }
            }
            Act::LoseAnswer => {
                if st.service.cloud_place(&plan_id).is_none()
                    && let BeginCloudWish::Open(open) = begin(&mut st.service, moves(&plan_id), &harness)
                {
                    let OpenCloudWishAction::CreateSchedule { attempt, on, purpose, .. } = open.action else {
                        unreachable!()
                    };
                    if st.cloud.schedule_enabled.is_none() && st.cloud.delayed_commit.is_none() {
                        st.cloud.delayed_commit = Some((on, st.cloud.cloud_now_ms));
                    }
                    let (res, _) = settle(
                        &mut st.service,
                        CloudWishAnswer::Created {
                            attempt,
                            account: acct.clone(),
                            id: plan_id.clone(),
                            purpose,
                            reply: CloudCreateReply::Unclear,
                        },
                        true,
                        &harness,
                    );
                    res.unwrap();
                }
            }
            Act::Retry => {
                if st.service.cloud_place(&plan_id).is_none()
                    && let BeginCloudWish::Open(open) = begin(&mut st.service, moves(&plan_id), &harness)
                {
                    let OpenCloudWishAction::CreateSchedule { attempt, on, purpose, .. } = open.action else {
                        unreachable!()
                    };
                    let reply = if st.cloud.delayed_commit.is_some() && !step.is_multiple_of(2) {
                        // Press #2 gets definite 4xx before Press #1 commits on server; Press #1 then commits!
                        st.cloud.commit_delayed();
                        CloudCreateReply::CertainlyNotMade
                    } else {
                        st.cloud.delayed_commit = None;
                        st.cloud.set_schedule(on, st.cloud.cloud_now_ms);
                        CloudCreateReply::Made(Box::new(make_place(on, st.cloud.cloud_now_ms)))
                    };
                    st.cloud.maybe_fire();
                    let (res, _) = settle(
                        &mut st.service,
                        CloudWishAnswer::Created {
                            attempt,
                            account: acct.clone(),
                            id: plan_id.clone(),
                            purpose,
                            reply,
                        },
                        true,
                        &harness,
                    );
                    res.unwrap();
                }
            }
            Act::Disable => {
                let want = !st.service.task(&plan_id).unwrap().enabled;
                if let BeginCloudWish::Open(open) =
                    begin(&mut st.service, CloudWish::Turn { id: plan_id.clone(), enabled: want }, &harness)
                    && let OpenCloudWishAction::TurnSchedule { id, on, enabled, .. } = open.action
                {
                    st.cloud.set_schedule(on, st.cloud.cloud_now_ms);
                    st.cloud.maybe_fire();
                    let (res, _) = settle(
                        &mut st.service,
                        CloudWishAnswer::Turned { id, enabled, place: Box::new(make_place(on, st.cloud.cloud_now_ms)) },
                        true,
                        &harness,
                    );
                    res.unwrap();
                }
            }
            Act::Pause => {
                let want = !st.service.shown_paused_for(Some(&acct));
                if let BeginCloudWish::Open(open) = begin(&mut st.service, CloudWish::PauseAll(want), &harness)
                    && let OpenCloudWishAction::PauseAll { paused, turns } = open.action
                {
                    let mut places = Vec::new();
                    for t in turns {
                        if t.schedule == sch_id {
                            st.cloud.set_schedule(t.on, st.cloud.cloud_now_ms);
                        }
                        let next_due = t.on.then(|| {
                            if st.cloud.cloud_now_ms < SLOT_0900_MS {
                                at(SLOT_0900_MS)
                            } else {
                                at(SLOT_0900_MS + 86_400_000)
                            }
                        });
                        places
                            .push((t.id, CloudPlace::of_remote(t.schedule, cloud_owner.clone(), t.on, next_due, None)));
                    }
                    st.cloud.maybe_fire();
                    let (res, _) = settle(
                        &mut st.service,
                        CloudWishAnswer::PauseAll {
                            account: acct.clone(),
                            paused,
                            places,
                            settled: Some((paused, true)),
                            elsewhere: None,
                        },
                        true,
                        &harness,
                    );
                    res.unwrap();
                }
            }
            Act::Restart => {
                st.service = AutomationService::load(&harness.storage).unwrap();
                st.service.realign_schedules(&harness.ctx());
            }
            Act::ClockSetBack => {
                // Cross 09:00:00 in real time first so whichever side owns 09:00 executes it, then set local clock back.
                harness.clock.advance_millis(20_000);
                st.local_now_ms += 20_000;
                st.cloud.cloud_now_ms += 20_000;
                st.cloud.maybe_fire();
                st.service.tick(&harness.ctx()).unwrap();
                let delta = if step.is_multiple_of(2) { -15_000 } else { -600_000 };
                harness.clock.shift_wall_millis(delta);
                st.local_now_ms += delta;
                st.service.realign_schedules(&harness.ctx());
            }
        }
        if let Some(bytes) = harness.storage.get() {
            st.disk = bytes;
        }
    };

    let verify_end = |mut st: WalkState, seq: &[Act]| {
        let harness = Harness::at(st.local_now_ms);
        for _ in 0..st.next_req {
            let _ = codepuppy_contracts::ports::IdMintPort::mint_request_id(&harness.ids);
        }
        harness.engine.set_account(Some(acct.clone()));
        harness.storage.put(&st.disk);

        // Advance real cloud & local clock by 30s (crossing 09:00:00 if not yet crossed).
        harness.clock.advance_millis(30_000);
        st.local_now_ms += 30_000;
        st.cloud.cloud_now_ms += 30_000;
        st.cloud.maybe_fire();

        // Run background `look()` (even if local clock is still behind 09:00:00 after a -10m setback!).
        if let Some(record) =
            st.service.cloud_ledger_record(cloud_owner.clone(), harness.clock.now_utc(), InFlightCloudWishes::default())
        {
            let mut fired = Vec::new();
            if st.cloud.fired_0900 && slot_0900 >= record.since {
                fired.push((sch_id.clone(), paid_job.clone(), slot_0900));
            }
            let runs: Vec<CloudRun> =
                record
                    .open_runs_with_fired(&fired, |sid, auto| {
                        st.cloud.schedule_enabled.is_some() && sid == &sch_id && auto == &plan_id
                    })
                    .into_iter()
                    .map(|r| {
                        if r.job == paid_job {
                            r.with_completed_answer(Some(String::from("Paid-0900")), None)
                        } else {
                            r
                        }
                    })
                    .collect();
            let (adopted, orphan_entries) = record.partition_orphans(|auto, tasks| {
                st.cloud.schedule_enabled.is_some() && tasks.contains_key(&sch_id) && auto == &plan_id
            });
            let mut orphans: Vec<_> = adopted.into_iter().map(|a| (a, None)).collect();
            for o in orphan_entries {
                st.cloud.delete_schedule();
                orphans.push((o.attempt.clone(), None));
            }
            let places =
                st.cloud.schedule_enabled.into_iter().map(|en| make_place(en, st.cloud.cloud_now_ms)).collect();
            st.service
                .apply_cloud_look(
                    &acct,
                    CloudLookUpdate { places, orphans, runs, ..CloudLookUpdate::default() },
                    &harness.ctx(),
                )
                .unwrap();
        }

        // Now advance local clock past 09:01:00 (including catching up from any -10m setback) and run local `tick()`.
        let catch_up_ms = (SLOT_0900_MS + 60_000).saturating_sub(st.local_now_ms);
        if catch_up_ms > 0 {
            harness.clock.advance_millis(u32::try_from(catch_up_ms).unwrap());
        }
        st.service.tick(&harness.ctx()).unwrap();

        let cloud_paid = usize::from(st.cloud.fired_0900);
        let history = st.service.history(&plan_id);
        let all_local_runs = history.len();
        let current_clock_local_runs = history.iter().filter(|r| !r.from_other_clock).count();

        if cloud_paid > 0 {
            assert_eq!(cloud_paid + all_local_runs, 1, "slot paid twice (cloud + local) on {seq:?}");
            assert_eq!(
                st.service.cloud_run(&paid_job).and_then(|r| r.answer.as_ref()).map(|a| a.summary.as_str()),
                Some("Paid-0900"),
                "paid result lost/unknown on {seq:?}"
            );
        } else {
            assert!(current_clock_local_runs <= 1, "local slot ran twice on {seq:?}");
        }
    };

    fn dfs(
        state: &WalkState,
        seq: &mut Vec<Act>,
        checked: &mut usize,
        apply_act: &dyn Fn(&mut WalkState, Act, usize),
        verify_end: &dyn Fn(WalkState, &[Act]),
    ) {
        if seq.len() == 5 {
            return;
        }
        let step = seq.len() + 1;
        for act in ACTS {
            let mut next = state.clone();
            seq.push(act);
            apply_act(&mut next, act, step);
            verify_end(next.clone(), seq);
            *checked += 1;
            dfs(&next, seq, checked, apply_act, verify_end);
            seq.pop();
        }
    }

    let mut checked = 0usize;
    let mut seq = Vec::with_capacity(5);
    dfs(&init, &mut seq, &mut checked, &apply_act, &verify_end);
    assert_eq!(checked, 7 + 49 + 343 + 2_401 + 16_807);
}

#[test]
fn unsettled_paid_runs_survive_history_pruning_and_first_list_failure() {
    let harness = Harness::at(START);
    let mut service = hourly_in_the_cloud(&harness);
    let id = automation("auto_1");
    let acct = account("acct_a");

    // Item 167: 404 before `files_listed` keeps the completed run unsettled (`awaits_files = true, missing = 0`).
    let waiting = run("job_unsettled_0", START, CloudJobState::Completed)
        .with_completed_answer(Some(String::from("Paid answer")), None)
        .with_file_list_failure(true);
    assert_eq!(
        (waiting.is_settled(), waiting.awaits_files, waiting.files_listed, waiting.missing),
        (false, true, false, 0),
    );

    // Item 86: 105 later runs settle. As long as the cloud is asked from `job_unsettled_0` on, it names all of them
    // again, so none is let go of: it would be delivered as a new one.
    let mut batch = vec![waiting];
    for idx in 1..=105_i64 {
        batch.push(run(&format!("job_settled_{idx}"), START + idx, CloudJobState::Completed));
    }
    service.record_cloud_runs(batch, &harness.ctx()).unwrap();
    let later = at(START + 14 * 24 * 3_600_000);
    assert_eq!(
        (
            service.cloud_run(&CloudJobId::new("job_unsettled_0").unwrap()).is_some(),
            service.cloud_run(&CloudJobId::new("job_settled_1").unwrap()).is_some(),
            service.cloud_history(&id).count(),
            service.cloud_runs_since(&acct, later),
        ),
        (true, true, 106, at(START)),
    );

    // Once listed (`files_listed = true`) with 1 pending file, a later 404 settles the run with `missing = 1`.
    let listed_then_gone = service
        .cloud_run(&CloudJobId::new("job_unsettled_0").unwrap())
        .unwrap()
        .clone()
        .with_saved_files(1, Vec::new(), 0, true, true)
        .with_file_list_failure(true);
    assert_eq!((listed_then_gone.is_settled(), listed_then_gone.missing), (true, 1));
    // With it settled the cloud is asked from the last one on, and the oldest go down to what a history holds.
    service.record_cloud_runs(vec![listed_then_gone], &harness.ctx()).unwrap();
    assert_eq!(
        (
            service.cloud_run(&CloudJobId::new("job_settled_5").unwrap()).is_none(),
            service.cloud_run(&CloudJobId::new("job_settled_6").unwrap()).is_some(),
            service.cloud_history(&id).count(),
            service.cloud_runs_since(&acct, later),
        ),
        (true, true, crate::runner::MAX_HISTORY_PER_AUTOMATION, at(START + 105)),
    );
}

/// The change that `press` waits for, taken on for `of` and in line.
fn accepts(
    service: &mut AutomationService,
    queue: &mut ChangeQueue<&'static str>,
    wish: CloudWish,
    of: &AccountId,
    press: Option<&'static str>,
    harness: &Harness,
) -> RequestId {
    let id = service.accept_change(wish, Some(of.clone()), &harness.ctx()).unwrap();
    if let Some(press) = press {
        queue.waits_for(id.clone(), press);
    }
    id
}

#[test]
fn a_change_is_owed_to_its_account_until_it_took_effect() {
    let harness = Harness::at(START);
    let (a, b) = (account("acct_a"), account("acct_b"));
    let mut service = hourly_in_the_cloud(&harness);
    let id = automation("auto_1");
    let here = AutomationTask { id: automation("auto_here"), ..service.task(&id).unwrap().clone() };
    service.upsert_task(here.clone(), &harness.ctx()).unwrap();
    let mut queue = ChangeQueue::default();
    let (first, second) = (AccountEpoch::new(1), AccountEpoch::new(2));
    let off = CloudWish::Turn { id: id.clone(), enabled: false };
    let owed = accepts(&mut service, &mut queue, off, &a, None, &harness);

    // Under another account it waits, over a restart as well, and holds nothing of that one up.
    harness.engine.set_account(Some(b.clone()));
    let mut service = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(queue.take_next(&service, Some(&b), first, harness.clock.monotonic()), None);
    let there = CloudWish::Turn { id: here.id.clone(), enabled: false };
    let of_b = accepts(&mut service, &mut queue, there, &b, Some("off"), &harness);
    assert_eq!(queue.take_next(&service, Some(&b), first, harness.clock.monotonic()), Some(of_b.clone()));
    assert_eq!(service.begin_change(&of_b, None, true, &harness.ctx()), Ok(BeginCloudWish::default()));
    assert_eq!((queue.end(&of_b), service.task(&here.id).unwrap().enabled), (Some("off"), false));

    // Nobody is told that the cloud gave no answer, so it stays owed and is tried again once that answers.
    harness.engine.set_account(Some(a.clone()));
    let nobody = ChangeHeard { is_current: true, ..ChangeHeard::default() };
    for _ in 0..2 {
        assert_eq!(queue.take_next(&service, Some(&a), second, harness.clock.monotonic()), Some(owed.clone()));
        let begun = service.begin_change(&owed, Some(owner()), false, &harness.ctx()).unwrap();
        assert!(matches!(begun, BeginCloudWish::Open(_)), "{begun:?}");
        assert!(service.settle_change(&owed, None, nobody, &harness.ctx()).0.is_ok());
        assert_eq!((queue.rest(&owed, |_| false), service.is_owed(&owed)), (None, true));
        assert_eq!(
            queue.take_next(&service, Some(&a), second, harness.clock.monotonic()),
            None,
            "not again before something is different"
        );
        queue.try_again();
    }

    // It is let go of in the write that carries what it did.
    let stopped = CloudPlace { enabled: false, next_due: None, ..place("sch_1") };
    let done = CloudWishAnswer::Turned { id: id.clone(), enabled: false, place: Box::new(stopped) };
    assert!(service.settle_change(&owed, Some(done), nobody, &harness.ctx()).0.is_ok());
    let stored = AutomationService::load(&harness.storage).unwrap();
    assert_eq!((stored.task(&id).unwrap().enabled, stored.accepted_changes()), (false, &[][..]));

    // What the cloud does not do ends, and so does what somebody is told of.
    for heard in [ChangeHeard { is_refused: true, ..nobody }, ChangeHeard { is_told: true, ..nobody }] {
        let on = CloudWish::Turn { id: id.clone(), enabled: true };
        let refused = accepts(&mut service, &mut queue, on, &a, None, &harness);
        service.begin_change(&refused, Some(owner()), heard.is_told, &harness.ctx()).unwrap();
        assert!(service.settle_change(&refused, None, heard, &harness.ctx()).0.is_ok());
        assert_eq!(AutomationService::load(&harness.storage).unwrap().accepted_changes(), []);
    }
}

/// The application dies while the cloud makes a new one: the schedule that may be there by then is not taken away as
/// nobody's, the next start asks for the same one again, and it is there once.
#[test]
fn a_new_one_in_the_cloud_is_there_once_after_a_crash_while_it_was_made() {
    use crate::runner::{CloudCreateReply, InFlightCloudWishes, OpenCloudWishAction, TaskOptions};

    let harness = Harness::at(START);
    let a = account("acct_a");
    harness.engine.set_account(Some(a.clone()));
    let mut service = hourly_in_the_cloud(&harness);
    let task = AutomationTask { id: automation("auto_new"), ..service.task(&automation("auto_1")).unwrap().clone() };
    let options = TaskOptions::default();
    let make = CloudWish::Make { task: Box::new(task.clone()), project: None, options, in_cloud: true };
    let owed = service.accept_change(make, Some(a.clone()), &harness.ctx()).unwrap();
    let begun = |service: &mut AutomationService| {
        let begun = service.begin_change(&owed, Some(owner()), false, &harness.ctx()).unwrap();
        let BeginCloudWish::Open(open) = begun else { panic!("{begun:?}") };
        let OpenCloudWishAction::CreateSchedule { attempt, id, purpose, .. } = open.action else { panic!("{open:?}") };
        (attempt, id, purpose)
    };
    let (lost, ..) = begun(&mut service);

    let mut service = AutomationService::load(&harness.storage).unwrap();
    let record = |service: &AutomationService| {
        service.cloud_ledger_record(owner(), harness.clock.now_utc(), InFlightCloudWishes::default()).unwrap()
    };
    assert_eq!((record(&service).orphans, service.is_owed(&owed)), (Vec::new(), true));
    let (attempt, id, purpose) = begun(&mut service);
    let reply = CloudCreateReply::Made(Box::new(place("sch_new")));
    let made = CloudWishAnswer::Created { attempt, account: a, id, purpose, reply };
    let heard = ChangeHeard { is_current: true, ..ChangeHeard::default() };
    assert!(service.settle_change(&owed, Some(made), heard, &harness.ctx()).0.is_ok());

    let service = AutomationService::load(&harness.storage).unwrap();
    let there = service.tasks().filter(|known| known.id == task.id).count();
    let record = record(&service);
    let (adopted, goes) = record.partition_orphans(|id, tasks| tasks.values().any(|kept| &kept.automation == id));
    assert_eq!((there, service.is_owed(&owed), adopted, goes.len()), (1, false, vec![lost], 0));
}

#[test]
fn changes_of_one_automation_go_one_after_the_other_and_the_last_word_counts() {
    let harness = Harness::at(START);
    let a = account("acct_a");
    harness.engine.set_account(Some(a.clone()));
    let mut service = hourly_in_the_cloud(&harness);
    let (one, other) = (automation("auto_1"), automation("auto_here"));
    let here = AutomationTask { id: other.clone(), ..service.task(&one).unwrap().clone() };
    service.upsert_task(here, &harness.ctx()).unwrap();
    let mut queue = ChangeQueue::default();
    let epoch = AccountEpoch::new(1);
    let name = |name: &str| CloudWish::Save { id: one.clone(), change: TaskSettingChange::Name(name.to_owned()) };
    let turn = |id: &AutomationId, enabled| CloudWish::Turn { id: id.clone(), enabled };
    let mut takes = |service: &mut _, wish, press| accepts(service, &mut queue, wish, &a, Some(press), &harness);
    let named = takes(&mut service, name("one"), "name");
    let off = takes(&mut service, turn(&one, false), "off");
    let elsewhere = takes(&mut service, turn(&other, false), "elsewhere");
    let pause = takes(&mut service, CloudWish::PauseAll(true), "pause");
    let next = |queue: &mut ChangeQueue<_>, service: &AutomationService| {
        queue.take_next(service, Some(&a), epoch, harness.clock.monotonic())
    };
    assert_eq!(
        [next(&mut queue, &service), next(&mut queue, &service)],
        [Some(named.clone()), Some(elsewhere.clone())]
    );
    assert_eq!(next(&mut queue, &service), None, "one of the same automation waits, and all of them for each");

    // Switched on again before that had its turn: only the last word is carried out, and nobody waits for the first.
    let on = accepts(&mut service, &mut queue, turn(&one, true), &a, Some("on"), &harness);
    assert_eq!(queue.take_quiet(&service), ["off"]);
    assert!(!service.is_owed(&off));
    for id in [&named, &elsewhere] {
        service.begin_change(id, Some(owner()), true, &harness.ctx()).unwrap();
        let heard = ChangeHeard { is_current: true, is_told: true, is_refused: false };
        service.settle_change(id, None, heard, &harness.ctx()).0.unwrap();
        queue.end(id);
    }
    assert_eq!(next(&mut queue, &service), Some(pause.clone()), "it was wanted before that");
    assert_eq!(next(&mut queue, &service), None);
    queue.end(&pause);
    service.begin_change(&pause, Some(owner()), true, &harness.ctx()).unwrap();
    assert_eq!((next(&mut queue, &service), service.pause_wish_of(&a)), (Some(on), Some(true)));
}

/// A switch-off that waited long ends what waited as it was pressed, and not what the user started since.
#[test]
fn a_switch_off_ends_no_run_that_was_started_after_it() {
    let harness = Harness::at(START);
    let a = account("acct_a");
    harness.engine.set_account(Some(a.clone()));
    let mut service = hourly_in_the_cloud(&harness);
    let id = automation("auto_1");
    let here = AutomationTask { id: automation("auto_here"), ..service.task(&id).unwrap().clone() };
    service.upsert_task(here.clone(), &harness.ctx()).unwrap();
    service.run_now(&here.id, &harness.ctx()).unwrap();
    let owed =
        service.accept_change(CloudWish::Turn { id: id.clone(), enabled: false }, Some(a), &harness.ctx()).unwrap();
    service.run_now(&id, &harness.ctx()).unwrap();
    service.begin_change(&owed, Some(owner()), true, &harness.ctx()).unwrap();
    let place = Box::new(CloudPlace { enabled: false, ..place("sch_1") });
    let turned = CloudWishAnswer::Turned { id: id.clone(), enabled: false, place };
    let heard = ChangeHeard { is_current: true, is_told: true, is_refused: false };
    service.settle_change(&owed, Some(turned), heard, &harness.ctx()).0.unwrap();
    let phases: Vec<_> = service.history(&id).into_iter().map(|run| run.phase.clone()).collect();
    assert_eq!((service.task(&id).unwrap().enabled, phases), (false, vec![RunPhase::Queued]));
}

/// Whichever way the cloud of one account was asked for it, and whichever way somebody else wants it: it has one place
/// it is started from at any time, and none before it is known what that cloud has.
#[test]
fn an_automation_one_cloud_may_have_is_started_by_nobody_else() {
    use crate::StartedBy;
    use crate::runner::{CloudCreateReply, OpenCloudWishAction, TaskOptions};

    let (a, b, id) = (account("acct_a"), account("acct_b"), automation("auto_1"));
    let of_b = CloudOwner { account: b.clone(), name: String::from("b@example.test") };
    let is_told = ChangeHeard { is_current: true, is_told: true, is_refused: false };
    for (is_there, gone) in [(true, false), (true, true), (false, false)] {
        let on = CloudWish::Turn { id: id.clone(), enabled: true };
        let moves = |to| CloudWish::Save { id: id.clone(), change: TaskSettingChange::InCloud(to) };
        let harness = Harness::at(START);
        let task = hourly_in_the_cloud(&harness).task(&id).unwrap().clone();
        let make = |in_cloud| {
            let (task, options) = (Box::new(task.clone()), TaskOptions::default());
            CloudWish::Make { task, project: None, options, in_cloud }
        };
        let (asks, comes_here) = match (is_there, gone) {
            (false, _) => (vec![make(true)], make(false)),
            (true, false) => (vec![moves(true)], moves(false)),
            (true, true) => (vec![moves(true), on.clone()], moves(false)),
        };
        for (first, second) in asks.iter().flat_map(|first| asks.iter().map(move |second| (first, second))) {
            let harness = Harness::at(START);
            harness.engine.set_account(Some(a.clone()));
            let mut service = hourly_in_the_cloud(&harness);
            if !is_there {
                service.delete_task(&id, &harness.ctx()).unwrap();
            } else if gone {
                assert!(service.cloud_has(&a, &[], &harness.ctx()));
            } else {
                service.move_task(&id, None, &harness.ctx()).unwrap();
            }
            let case = format!("{first:?}, then {second:?}");

            // The cloud of A was asked, and nobody heard.
            let asked = service.accept_change(first.clone(), Some(a.clone()), &harness.ctx()).unwrap();
            let begun = service.begin_change(&asked, Some(owner()), true, &harness.ctx()).unwrap();
            let BeginCloudWish::Open(open) = begun else { panic!("{case}: {begun:?}") };
            let OpenCloudWishAction::CreateSchedule { attempt, purpose, .. } = open.action else { panic!("{case}") };
            let (account, reply) = (a.clone(), CloudCreateReply::Unclear);
            let unheard =
                CloudWishAnswer::Created { attempt: attempt.clone(), account, id: id.clone(), purpose, reply };
            service.settle_change(&asked, Some(unheard), is_told, &harness.ctx()).0.unwrap();
            assert_eq!(
                (service.started_by(&id), service.is_owed(&asked)),
                (StartedBy::MaybeCloudOf(&a), false),
                "{case}"
            );

            // B wants it in its own: that is kept, over a restart and while A is back as well, and nobody hears a refusal.
            harness.engine.set_account(Some(b.clone()));
            let mut queue = ChangeQueue::default();
            let wanted = accepts(&mut service, &mut queue, second.clone(), &b, Some("mine"), &harness);
            let begun = service.begin_change(&wanted, Some(of_b.clone()), true, &harness.ctx());
            assert_eq!((begun, service.is_owed(&wanted)), (Ok(BeginCloudWish::default()), true), "{case}");
            let mut service = AutomationService::load(&harness.storage).unwrap();
            let next = |queue: &mut ChangeQueue<_>, service: &AutomationService, of: &AccountId, epoch| {
                queue.take_next(service, Some(of), AccountEpoch::new(epoch), harness.clock.monotonic())
            };
            assert_eq!((next(&mut queue, &service, &b, 1), next(&mut queue, &service, &a, 2)), (None, None), "{case}");
            assert_eq!(
                (queue.take_quiet(&service), service.pending_cloud_schedules().len()),
                (vec!["mine"], 1),
                "{case}"
            );

            // Neither does this computer start it when it is to be here, but for whoever starts it by hand.
            let stored = harness.storage.get().unwrap();
            let mut here = AutomationService::load(&harness.storage).unwrap();
            let home = here.accept_change(comes_here.clone(), Some(b.clone()), &harness.ctx()).unwrap();
            here.begin_change(&home, Some(of_b.clone()), true, &harness.ctx()).unwrap();
            let mut left = ChangeQueue::default();
            while let Some(on) = next(&mut left, &here, &b, 1) {
                assert_eq!(
                    here.begin_change(&on, None, false, &harness.ctx()),
                    Ok(BeginCloudWish::default()),
                    "{case}"
                );
                left.end(&on);
            }
            assert!(here.cloud_place(&id).is_none() && here.is_moving_to_cloud(&id), "{case}");
            harness.clock.advance_millis(2 * HOUR);
            assert_eq!(here.due_at(&harness.clock, &service_zone()), DueWork::Nothing, "{case}");
            assert!(here.tick(&harness.ctx()).unwrap().started.is_empty(), "{case}");
            here.run_now(&id, &harness.ctx()).unwrap();

            // It is known: what that cloud may have started is not started here, and B's has its turn.
            here.apply_orphan_outcome(&attempt, None, &harness.ctx()).unwrap();
            let unknown = here.cloud_passes(&id).iter().filter(|pass| pass.reason == "unknown").count();
            assert_eq!((here.started_by(&id), unknown), (StartedBy::ThisComputer, 2), "{case}");
            assert_ne!(here.due_at(&harness.clock, &service_zone()), DueWork::Start, "{case}");
            assert!(here.tick(&harness.ctx()).unwrap().started.is_empty(), "{case}");

            harness.storage.put(&stored);
            service.apply_orphan_outcome(&attempt, None, &harness.ctx()).unwrap();
            assert_eq!(next(&mut queue, &service, &a, 3), None, "{case}");
            assert_eq!(next(&mut queue, &service, &b, 4), Some(wanted.clone()), "{case}");
            let begun = service.begin_change(&wanted, Some(of_b.clone()), false, &harness.ctx()).unwrap();
            assert!(matches!(begun, BeginCloudWish::Open(_)), "{case}: {begun:?}");
            assert_eq!(service.started_by(&id), StartedBy::MaybeCloudOf(&b), "{case}");
        }
    }
}

/// The disk took the wish and then nothing for a while. No time that comes meanwhile is one of how it was before.
#[test]
fn what_was_changed_here_and_not_done_yet_holds_the_automation() {
    use crate::StartedBy;

    let id = automation("auto_1");
    let off = CloudWish::Turn { id: id.clone(), enabled: false };
    let prompt = CloudWish::Save { id: id.clone(), change: TaskSettingChange::Prompt(String::from("别的")) };
    for (wish, of) in [(off.clone(), None), (off, Some("acct_a")), (prompt, None), (CloudWish::PauseAll(true), None)] {
        let harness = Harness::at(START);
        let mut service = hourly_in_the_cloud(&harness);
        service.move_task(&id, None, &harness.ctx()).unwrap();
        let account = of.map(account);
        harness.engine.set_account(account.clone());
        let owed = service.accept_change(wish.clone(), account.clone(), &harness.ctx()).unwrap();
        let mut queue = ChangeQueue::<()>::default();
        let mut next = |service: &AutomationService, after| {
            harness.clock.advance_millis(after);
            queue.take_next(service, account.as_ref(), AccountEpoch::new(1), harness.clock.monotonic()).inspect(|id| {
                queue.rest(id, |()| false);
            })
        };
        assert_eq!(next(&service, 0), Some(owed.clone()), "{wish:?}");
        harness.storage.fail_next_write(MutationFailure::definite(StorageFailure::StorageFull));
        assert!(service.begin_change(&owed, None, false, &harness.ctx()).is_err());
        assert_eq!((service.is_owed(&owed), service.started_by(&id)), (true, StartedBy::NobodyYet), "{wish:?}");

        harness.clock.advance_millis(HOUR);
        assert_eq!(service.due_at(&harness.clock, &service_zone()), DueWork::Nothing, "{wish:?}");
        assert!(service.tick(&harness.ctx()).unwrap().started.is_empty(), "{wish:?}");
        assert_eq!(service.history(&id).len(), 0, "{wish:?}");

        // It is tried again without a cloud, and not all the time.
        assert_eq!(
            [next(&service, 0), next(&service, 4_000), next(&service, 1_000)],
            [Some(owed.clone()), None, Some(owed.clone())]
        );
        service.begin_change(&owed, None, false, &harness.ctx()).unwrap();
        assert_eq!((service.is_owed(&owed), service.started_by(&id)), (false, StartedBy::ThisComputer), "{wish:?}");
        let is_off = !service.task(&id).unwrap().enabled || service.paused();
        let started = service.tick(&harness.ctx()).unwrap().started.len();
        assert_eq!(started, usize::from(!is_off), "{wish:?}");
    }
}

/// Two accounts want an automation in their cloud, and neither has it: the last word counts for both.
#[test]
fn of_two_clouds_the_one_that_was_wanted_last_gets_it() {
    let harness = Harness::at(START);
    let (a, b, id) = (account("acct_a"), account("acct_b"), automation("auto_1"));
    let mut service = hourly_in_the_cloud(&harness);
    service.move_task(&id, None, &harness.ctx()).unwrap();
    let moves = || CloudWish::Save { id: id.clone(), change: TaskSettingChange::InCloud(true) };
    let first = service.accept_change(moves(), Some(a.clone()), &harness.ctx()).unwrap();
    harness.engine.set_account(Some(a.clone()));
    service.begin_change(&first, Some(owner()), false, &harness.ctx()).unwrap();
    assert!(service.is_owed(&first), "nobody was told anything, so it is tried again");

    let last = service.accept_change(moves(), Some(b.clone()), &harness.ctx()).unwrap();
    assert_eq!((service.is_owed(&first), service.is_owed(&last)), (false, true));
    let looked = service.cloud_ledger_record(owner(), harness.clock.now_utc(), Default::default()).unwrap();
    assert_eq!(looked.orphans.len(), 1, "what its cloud may have goes");
}
