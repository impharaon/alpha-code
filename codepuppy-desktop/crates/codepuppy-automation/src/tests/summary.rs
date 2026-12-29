//! What the pages say of the tasks: one pass over the runs, one order of what is true, and equal times that keep theirs.

use std::cell::Cell;
use std::collections::BTreeSet;

use codepuppy_contracts::entities::{
    AccountId, AutomationRunId, CanonicalDirectory, CloudJobId, CloudScheduleId, MessageId, PreviewResourceRef,
    RequestId, SessionId, StagedPromptRef, WorkspaceId,
};

use super::{Harness, StageScript, at, automation};
use crate::runner::{AutomationsDocument, CloudJobState, CloudOwner, CloudPass, CloudPlace, CloudRun, TaskEntry};
use crate::{
    AcceptedChange, AutomationService, AutomationTask, CatchUpPolicy, CloudWish, Hindrance, Ran, RunCounts,
    RunFailureReason, RunPhase, RunRecord, RunState, ScheduleSpec, Summary, TaskOptions, TaskStanding,
};

const START: i64 = 1_797_814_800_000;
const MINUTE: i64 = 60_000;

fn task(id: &str) -> TaskEntry {
    TaskEntry {
        task: AutomationTask {
            id: automation(id),
            name: id.to_owned(),
            prompt: String::from("整理今天的提交"),
            enabled: true,
            schedule: ScheduleSpec::Interval { every_minutes: 60 },
            catch_up: CatchUpPolicy::SkipMissed,
            anchor: at(START),
            next_due: Some(at(START + 60 * MINUTE)),
        },
        agent: None,
        workspace_directory: None,
        options: TaskOptions::default(),
        cloud: None,
        cloud_passes: Vec::new(),
    }
}

fn in_cloud(id: &str) -> TaskEntry {
    let place = CloudPlace {
        schedule: CloudScheduleId::new(format!("sch_{id}")).unwrap(),
        owner: CloudOwner { account: AccountId::new("acct_a").unwrap(), name: String::from("a") },
        enabled: true,
        next_due: Some(at(START + 60 * MINUTE)),
        stopped_by: None,
        was_due: false,
        wish: None,
    };
    TaskEntry { cloud: Some(place), ..task(id) }
}

/// The run `name` of `of` that began `minutes` after the start and, once it is over, took two of them.
fn run(of: &str, name: &str, minutes: i64, phase: RunPhase) -> RunRecord {
    let run_id = AutomationRunId::new(format!("run_{name}")).unwrap();
    let began = START + minutes * MINUTE;
    RunRecord {
        run_id: run_id.clone(),
        automation: automation(of),
        slot: at(began),
        catch_up: false,
        waited_for_engine: false,
        was_accepted: !matches!(phase, RunPhase::Queued | RunPhase::WaitsForEngine | RunPhase::PendingStage),
        project: None,
        staged: StagedPromptRef {
            run_id,
            session_id: SessionId::new(format!("ses_{name}")).unwrap(),
            message_id: MessageId::new(format!("msg_{name}")).unwrap(),
        },
        phase,
        stop_wanted: false,
        started_at: at(began),
        updated_at: at(began + 2 * MINUTE),
        cloud_jobs: Vec::new(),
        taken_in: BTreeSet::new(),
        summary: None,
        is_answer_unread: false,
        was_sign_in_unreadable: false,
        account: None,
        from_other_clock: false,
        by_hand: false,
    }
}

fn cloud_run(of: &str, job: &str, minutes: i64, state: CloudJobState) -> CloudRun {
    CloudRun {
        job: CloudJobId::new(job).unwrap(),
        automation: automation(of),
        owner: CloudOwner { account: AccountId::new("acct_a").unwrap(), name: String::from("a") },
        at: at(START + minutes * MINUTE),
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

fn pass(minutes: i64, reason: &str) -> CloudPass {
    CloudPass { at: at(START + minutes * MINUTE), reason: reason.to_owned() }
}

fn succeeded() -> RunPhase {
    let workspace_id = WorkspaceId::new("ws_1").unwrap();
    RunPhase::Succeeded {
        report: PreviewResourceRef::WorkspaceFile { workspace_id, relative_path: String::from("brief.md") },
    }
}

const FAILED: RunPhase = RunPhase::Failed { reason: RunFailureReason::TurnFailed };

fn running() -> RunPhase {
    RunPhase::Running { session_id: SessionId::new("ses_running").unwrap(), turn_id: None }
}

fn ledger(tasks: Vec<TaskEntry>, runs: Vec<RunRecord>, cloud_runs: Vec<CloudRun>) -> AutomationService {
    let harness = Harness::at(START);
    let document = AutomationsDocument { tasks, runs, cloud_runs, ..AutomationsDocument::default() };
    harness.storage.put(&serde_json::to_vec(&document).unwrap());
    AutomationService::load(&harness.storage).unwrap()
}

/// However many tasks there are, no run is looked at a second time.
#[test]
fn every_run_is_looked_at_once_for_all_tasks() {
    let entries: Vec<_> = (0..100).map(|of| task(&format!("task_{of}"))).collect();
    let runs = (0..1000).map(|name| {
        let phase = if name >= 900 { FAILED } else { succeeded() };
        run(&format!("task_{}", name % 100), &name.to_string(), name, phase)
    });
    let runs: Vec<_> = runs.collect();
    let without_runs = ledger(entries.clone(), Vec::new(), Vec::new());
    let service = ledger(entries, runs.clone(), Vec::new());
    let looks = Cell::new(0);
    let each = runs.iter().map(|run| (&run.automation, Ran::Here(run))).inspect(|_| looks.set(looks.get() + 1));
    // It is given to it once, so it can be read once.
    let summary = Summary::of(false, false, without_runs.summary().tasks, each);
    assert_eq!((looks.get(), summary.failed, summary.tasks.len()), (1000, 100, 100));
    assert_eq!(summary, service.summary());
    let counts = RunCounts { ended: 10, succeeded: 9, ..RunCounts::default() };
    assert!(summary.tasks.iter().all(|task| task.counts == counts && task.average_millis() == Some(2 * MINUTE)));
}

#[test]
fn what_is_true_of_a_task_is_told_apart_in_one_order() {
    use TaskStanding::{Failed, Paused, Rests};
    let off = |entry: TaskEntry| TaskEntry { task: AutomationTask { enabled: false, ..entry.task }, ..entry };
    let passed = |entry: TaskEntry, reason: &str| TaskEntry { cloud_passes: vec![pass(9, reason)], ..entry };
    let entries = vec![
        off(task("paused")),
        off(task("paused-runs")),
        task("unknown"),
        task("accepted"),
        task("two"),
        task("failed"),
        task("stopped"),
        passed(in_cloud("skipped"), "skipped_quota"),
        passed(in_cloud("not-begun"), "error"),
        in_cloud("cloud"),
        task("new"),
    ];
    let runs = vec![
        run("paused", "1", 1, FAILED),
        run("paused-runs", "2", 1, running()),
        run("unknown", "3", 1, RunPhase::PendingStage),
        run("accepted", "4", 1, RunPhase::Staged),
        run("two", "5", 1, running()),
        run("two", "6", 2, RunPhase::Queued),
        run("failed", "7", 1, succeeded()),
        run("failed", "8", 2, FAILED),
        run("stopped", "9", 1, FAILED),
        run("stopped", "10", 2, RunPhase::Cancelled),
        run("skipped", "11", 1, FAILED),
    ];
    let service = ledger(entries, runs, vec![cloud_run("cloud", "job_1", 1, CloudJobState::Queued)]);
    let summary = service.summary();
    let open = |id: &str| match summary.task(&automation(id)).unwrap().standing() {
        TaskStanding::Open(run) => (run.run.as_str().to_owned(), run.state),
        other => panic!("{id}: {other:?}"),
    };
    assert_eq!(open("paused-runs"), (String::from("run_2"), RunState::Running), "pausing it ends no run");
    assert_eq!(open("unknown"), (String::from("run_3"), RunState::Unknown));
    assert_eq!(open("accepted"), (String::from("run_4"), RunState::Accepted));
    assert_eq!(open("two"), (String::from("run_5"), RunState::Running), "the one at work before the one in line");
    let standing = |id: &str| summary.task(&automation(id)).unwrap().standing();
    assert_eq!(standing("paused"), Paused);
    assert_eq!(standing("failed"), Failed(at(START + 2 * MINUTE)));
    assert_eq!(standing("stopped"), Rests(Some(RunState::Stopped)), "the latest run counts");
    assert_eq!(standing("skipped"), Rests(Some(RunState::Skipped)));
    assert_eq!(standing("not-begun"), Failed(at(START + 9 * MINUTE)));
    assert_eq!(standing("cloud"), Rests(Some(RunState::Accepted)));
    assert_eq!(standing("new"), Rests(None));
    assert_eq!((summary.failed, summary.in_cloud), (2, 3));
    let counts = RunCounts { waiting: 1, running: 1, ..RunCounts::default() };
    assert_eq!(summary.task(&automation("two")).unwrap().counts, counts);
}

/// Of runs that began at the same time the one put on record later is the latest, for the summary as for the list.
#[test]
fn runs_of_the_same_time_keep_their_order() {
    let entry = TaskEntry { cloud_passes: vec![pass(1, "skipped_overlap")], ..in_cloud("same") };
    let runs = vec![
        run("same", "later", 2, succeeded()),
        run("same", "first", 1, succeeded()),
        run("same", "second", 1, FAILED),
    ];
    let cloud = vec![cloud_run("same", "job_1", 1, CloudJobState::Completed)];
    let named = |service: &AutomationService| {
        let runs = service.runs_of(&automation("same")).into_iter().map(|run| match run {
            Ran::Here(run) => run.run_id.as_str().to_owned(),
            Ran::InCloud(run) => run.job.as_str().to_owned(),
            Ran::Passed(pass) => pass.reason.clone(),
        });
        runs.collect::<Vec<_>>()
    };
    let service = ledger(vec![entry.clone()], runs.clone(), cloud);
    assert_eq!(named(&service), ["run_later", "skipped_overlap", "job_1", "run_second", "run_first"]);

    let of_one_time = ledger(vec![TaskEntry { cloud_passes: Vec::new(), ..entry }], runs[1..].to_vec(), Vec::new());
    assert_eq!(named(&of_one_time), ["run_second", "run_first"]);
    let latest = of_one_time.summary();
    assert_eq!(
        latest.tasks[0].standing(),
        TaskStanding::Failed(at(START + MINUTE)),
        "the list and its first row agree"
    );
}

#[test]
fn the_first_thing_that_hinders_a_task_is_said() {
    let mut late = run("late", "1", 1, succeeded());
    late.waited_for_engine = true;
    let never = RunRecord { was_accepted: false, ..run("never", "2", 1, RunPhase::Cancelled) };
    let never = RunRecord { waited_for_engine: true, ..never };
    let mut off = in_cloud("off");
    if let Some(place) = &mut off.cloud {
        (place.enabled, place.stopped_by) = (false, Some(String::from("stuck_job")));
    }
    let paused = TaskEntry { task: AutomationTask { enabled: false, ..task("paused").task }, ..task("paused") };
    let entries = vec![task("late"), task("never"), task("waits"), off, paused, in_cloud("cloud")];
    let summary =
        ledger(entries, vec![late, never, run("waits", "3", 1, RunPhase::WaitsForEngine)], Vec::new()).summary();
    let hinders = |id: &str, is_woken| summary.task(&automation(id)).unwrap().hindrance(is_woken);
    assert_eq!((hinders("late", true), hinders("late", false)), (Some(Hindrance::WasLate), Some(Hindrance::NotWoken)));
    assert_eq!(hinders("never", true), None, "it never began, so it did not begin late");
    assert_eq!(hinders("waits", false), Some(Hindrance::WaitsForEngine));
    assert_eq!(hinders("off", false), Some(Hindrance::StoppedByCloud("stuck_job")));
    assert_eq!((hinders("paused", false), hinders("cloud", false)), (None, None), "this computer wakes for neither");
}

/// Only an engine can say that it has a run. That it was sent, and why it ended, says nothing of it.
#[test]
fn a_run_was_accepted_when_an_engine_said_so() {
    let project = Some(CanonicalDirectory::new("/work/reports").unwrap());
    let id = automation("brief");
    for (script, has_it) in [
        (StageScript::Ok, true),
        (StageScript::LoseReceiptAdmitted, true),
        (StageScript::LoseReceiptNotAdmitted, false),
        (StageScript::Refuse, false),
    ] {
        let harness = Harness::at(START);
        let mut service = AutomationService::load(&harness.storage).unwrap();
        service.upsert_task_in(task("brief").task, project.clone(), TaskOptions::default(), &harness.ctx()).unwrap();
        harness.engine.script_stage(script);
        if script != StageScript::Ok {
            harness.engine.unreachable_for(1);
        }
        service.run_now(&id, &harness.ctx()).unwrap();
        let known = |service: &AutomationService| service.history(&id)[0].clone();
        assert_eq!(known(&service).was_accepted, script == StageScript::Ok, "{script:?}: nobody said so yet");
        if has_it {
            service.follow(&BTreeSet::new(), &harness.ctx());
            assert!(known(&service).was_accepted, "{script:?}: it was found there");
        }
        if !known(&service).phase.is_terminal() {
            service.stop(&known(&service).run_id, &harness.ctx()).unwrap();
            service.follow(&BTreeSet::new(), &harness.ctx());
        }
        let ended = known(&service);
        assert!(ended.phase.is_terminal(), "{script:?}: {:?}", ended.phase);
        assert_eq!((ended.chat().is_some(), ended.took_millis().is_some()), (has_it, has_it), "{script:?}");
        assert_eq!(AutomationService::load(&harness.storage).unwrap().history(&id), [&ended]);
    }
}

fn pause_wanted(account: &AccountId, paused: bool) -> AcceptedChange {
    AcceptedChange {
        zone: None,
        id: RequestId::new("request_pause").unwrap(),
        account: Some(account.clone()),
        wish: CloudWish::PauseAll(paused),
        runs: BTreeSet::new(),
        is_sent: true,
    }
}

#[test]
fn open_cloud_wishes_decide_what_the_summary_offers_once() {
    let mut home = in_cloud("home");
    home.task.next_due = None;
    home.cloud.as_mut().unwrap().wish = Some(crate::CloudTaskWish::BringHome);
    let mut removing = in_cloud("removing");
    removing.cloud.as_mut().unwrap().wish =
        Some(crate::CloudTaskWish::Remove { jobs: vec![CloudJobId::new("job_1").unwrap()] });
    let entries = vec![home, removing, in_cloud("stays"), task("local")];

    // 1. Open pause-all wish (`paused: false, PauseAll(true)` of acct_a): shown as paused for acct_a, untouched for acct_b.
    let acct_a = AccountId::new("acct_a").unwrap();
    let acct_b = AccountId::new("acct_b").unwrap();
    let harness = Harness::at(START);
    let doc = AutomationsDocument {
        paused: false,
        accepted: vec![pause_wanted(&acct_a, true)],
        tasks: entries.clone(),
        ..AutomationsDocument::default()
    };
    harness.storage.put(&serde_json::to_vec(&doc).unwrap());
    let service = AutomationService::load(&harness.storage).unwrap();
    let summary = service.summary_for(Some(&acct_a));
    assert_eq!(
        (
            service.paused(),
            service.is_effectively_paused_for(Some(&acct_a)),
            service.shown_paused_for(Some(&acct_a)),
            service.is_effectively_paused_for(Some(&acct_b)),
            service.shown_paused_for(Some(&acct_b)),
        ),
        (false, true, true, false, false)
    );
    assert_eq!((summary.is_paused, summary.is_pausing, summary.in_cloud), (true, true, 2));
    assert_eq!((service.shown_in_cloud(&automation("home")), summary.tasks[0].is_in_cloud), (false, false));
    assert!(summary.tasks[0].is_bringing_home && summary.tasks[0].is_paused);
    assert!(summary.tasks[1].is_removing && summary.tasks[1].next_run(at(START)).is_none());
    assert!(summary.tasks[2].is_in_cloud && summary.tasks[2].is_paused);
    assert!(!summary.tasks[3].is_in_cloud && summary.tasks[3].is_paused);
    let summary_b = service.summary_for(Some(&acct_b));
    assert!(!summary_b.is_paused && !summary_b.is_pausing && !summary_b.tasks[3].is_paused);

    // 2. Open resume-all wish (`paused: true, PauseAll(false)` of acct_a): execution still held, summary shows unpaused for acct_a.
    let mut paused_entries = entries;
    for entry in &mut paused_entries {
        if let Some(place) = &mut entry.cloud {
            place.enabled = false;
        }
    }
    let doc = AutomationsDocument {
        paused: true,
        accepted: vec![pause_wanted(&acct_a, false)],
        tasks: paused_entries,
        ..AutomationsDocument::default()
    };
    harness.storage.put(&serde_json::to_vec(&doc).unwrap());
    let service = AutomationService::load(&harness.storage).unwrap();
    let summary = service.summary_for(Some(&acct_a));
    assert_eq!(
        (service.paused(), service.is_effectively_paused_for(Some(&acct_a)), service.shown_paused_for(Some(&acct_a))),
        (true, true, false)
    );
    assert_eq!((summary.is_paused, summary.is_pausing), (false, true));
    assert!(!summary.tasks[0].is_paused && !summary.tasks[2].is_paused && !summary.tasks[3].is_paused);
}

#[test]
fn pending_task_wish_reads_moving_bringing_home_removing_and_pause_once_with_no_unkept_next_time() {
    use crate::PendingTaskWish;
    use crate::runner::PendingCloudSchedule;

    let mut home = in_cloud("home");
    home.cloud.as_mut().unwrap().wish = Some(crate::CloudTaskWish::BringHome);
    let mut removing = in_cloud("removing");
    removing.cloud.as_mut().unwrap().wish =
        Some(crate::CloudTaskWish::Remove { jobs: vec![CloudJobId::new("job_1").unwrap()] });
    let moving = task("moving");
    let plain = task("plain");
    let acct = AccountId::new("acct_a").unwrap();

    // Moving, bringing home, and removing while unpaused: one `open_wish` reading, `next_run` is None for every open wish.
    let harness = Harness::at(START);
    let doc = AutomationsDocument {
        tasks: vec![moving.clone(), home.clone(), removing.clone(), plain.clone()],
        pending_cloud_schedules: vec![PendingCloudSchedule {
            attempt: codepuppy_contracts::entities::RequestId::new("req_move_1").unwrap(),
            account: acct.clone(),
            automation: automation("moving"),
            since: at(START),
            first_slot: None,
            seen_until: at(START),
            project: None,
            schedule: None,
            jobs: Vec::new(),
            is_undecided: true,
        }],
        ..AutomationsDocument::default()
    };
    harness.storage.put(&serde_json::to_vec(&doc).unwrap());
    let summary = AutomationService::load(&harness.storage).unwrap().summary();
    let wishes: Vec<_> = summary.tasks.iter().map(|t| (t.open_wish, t.next_run(at(START)))).collect();
    assert_eq!(
        wishes,
        vec![
            (Some(PendingTaskWish::MovingToCloud), None),
            (Some(PendingTaskWish::BringingHome), None),
            (Some(PendingTaskWish::Removing), None),
            (None, Some(at(START + 60 * MINUTE))),
        ]
    );
    assert_eq!(summary.tasks[0].standing(), TaskStanding::Wish(PendingTaskWish::MovingToCloud));
    assert_eq!(summary.tasks[1].standing(), TaskStanding::Wish(PendingTaskWish::BringingHome));
    assert_eq!(summary.tasks[2].standing(), TaskStanding::Wish(PendingTaskWish::Removing));

    // Open pause-all (`Some(true)`) and resume-all (`Some(false)`) also hide any unkept next time for that account.
    let doc_pausing =
        AutomationsDocument { accepted: vec![pause_wanted(&acct, true)], tasks: vec![plain.clone()], ..doc.clone() };
    harness.storage.put(&serde_json::to_vec(&doc_pausing).unwrap());
    let s_pausing = AutomationService::load(&harness.storage).unwrap().summary_for(Some(&acct));
    assert_eq!(
        (s_pausing.tasks[0].open_wish, s_pausing.tasks[0].next_run(at(START))),
        (Some(PendingTaskWish::Pausing), None)
    );

    let doc_resuming =
        AutomationsDocument { paused: true, accepted: vec![pause_wanted(&acct, false)], tasks: vec![plain], ..doc };
    harness.storage.put(&serde_json::to_vec(&doc_resuming).unwrap());
    let s_resuming = AutomationService::load(&harness.storage).unwrap().summary_for(Some(&acct));
    assert_eq!(
        (s_resuming.tasks[0].open_wish, s_resuming.tasks[0].standing(), s_resuming.tasks[0].next_run(at(START))),
        (Some(PendingTaskWish::Resuming), TaskStanding::Wish(PendingTaskWish::Resuming), None)
    );
}
