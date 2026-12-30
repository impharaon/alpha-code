//! The write-ahead run ledger and the two-phase executor (AC-11).

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;

use codepuppy_contracts::entities::{
    AccountId, AutomationRunId, CanonicalDirectory, CloudJobId, MessageId, PartId, PreviewResourceRef, SessionId,
    StagedPromptRef, WorkspaceId,
};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::storage::StorageFailure;

use super::{Harness, StageScript, at, automation};
use crate::local_time::LocalZone;
use crate::runner::{
    AutomationTask, BeginOutcome, CloudJobState, CloudJobSteps, DueWork, LinkedCloudJob, RunFailureReason, RunPhase,
    RunRecord, TaskEdit, TaskOptions, TickReport, run_id_for,
};
use crate::schedule::{CatchUpPolicy, DueSlot, ScheduleSpec};
use crate::{AutomationService, Command, DomainError, RunLeft, RunRead, RunSheet, RunStage, TurnOutcome};

const HOUR: u32 = 3_600_000;
/// How long a run may work when its task says nothing.
const LIMIT: u32 = 60_000 * crate::runner::DEFAULT_LIMIT_MINUTES as u32;
/// Monday 2026-12-21 01:00 UTC.
const START: i64 = 1_797_814_800_000;

fn hourly(id: &str, catch_up: CatchUpPolicy) -> AutomationTask {
    AutomationTask {
        id: automation(id),
        name: String::from("每小时整理"),
        prompt: String::from("整理今天的提交并写一份简报"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        catch_up,
        anchor: at(START),
        next_due: None,
    }
}

fn report() -> PreviewResourceRef {
    PreviewResourceRef::WorkspaceFile {
        workspace_id: WorkspaceId::new("ws_1").unwrap(),
        relative_path: String::from("reports/brief.md"),
    }
}

fn slot(id: &str, millis: i64) -> DueSlot {
    DueSlot { automation: automation(id), slot: at(millis), catch_up: false, coalesced: 1 }
}

fn service_with(harness: &Harness, task: AutomationTask) -> AutomationService {
    let mut service = AutomationService::load(&harness.storage).unwrap();
    service.upsert_task(task, &harness.ctx()).unwrap();
    service
}

/// The user stops the run, and whoever has it is asked for that.
fn stopped(service: &mut AutomationService, run: &AutomationRunId, harness: &Harness) -> RunPhase {
    service.stop(run, &harness.ctx()).unwrap();
    service.follow(&BTreeSet::new(), &harness.ctx());
    service.run(run).unwrap().phase.clone()
}

fn started(outcome: &BeginOutcome) -> (&AutomationRunId, &RunPhase) {
    match outcome {
        BeginOutcome::Started { run_id, phase } => (run_id, phase),
        BeginOutcome::Duplicate { .. } => panic!("expected a new run, got {outcome:?}"),
    }
}

#[test]
fn run_ids_are_deterministic_per_slot() {
    let id = automation("auto_brief");
    assert_eq!(run_id_for(&id, at(START)).unwrap(), run_id_for(&id, at(START)).unwrap());
    assert_ne!(run_id_for(&id, at(START)).unwrap(), run_id_for(&id, at(START + 1)).unwrap());
    assert_ne!(run_id_for(&id, at(START)).unwrap(), run_id_for(&automation("auto_other"), at(START)).unwrap());
}

#[test]
fn a_run_stages_queued_without_resume_then_steers_the_same_item() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let (run_id, phase) = started(&outcome);
    let record = service.run(run_id).unwrap().clone();
    assert!(
        matches!(phase, RunPhase::Running { session_id, turn_id: Some(_) } if *session_id == record.staged.session_id)
    );

    let stages = harness.engine.stages.lock().unwrap();
    assert_eq!(stages.len(), 1);
    assert_eq!(stages[0].delivery, PromptDelivery::Queue);
    assert!(!stages[0].resume);
    assert_eq!(stages[0].staged, record.staged, "the pre-minted message id is staged");
    assert_eq!(harness.engine.execution_count(), 1);
}

#[test]
fn a_duplicate_wakeup_for_one_slot_starts_one_run() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let first = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let calls = harness.engine.calls();
    let second = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let (run_id, _) = started(&first);
    assert!(matches!(&second, BeginOutcome::Duplicate { run_id: again, .. } if again == run_id));
    assert_eq!(harness.engine.calls(), calls, "a duplicate makes no engine call");

    // A second timer firing at the same instant after a reload is a duplicate as well.
    let mut reloaded = AutomationService::load(&harness.storage).unwrap();
    let third = reloaded.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    assert!(matches!(third, BeginOutcome::Duplicate { .. }));
    assert_eq!(reloaded.history(&automation("auto_brief")).len(), 1);
    assert_eq!(harness.engine.stage_count(), 1);
    assert_eq!(harness.engine.execution_count(), 1);
}

#[test]
fn duplicate_ticks_for_the_same_due_slot_start_one_run() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.clock.advance_millis(HOUR);
    let first = service.tick(&harness.ctx()).unwrap();
    assert_eq!(first.started.len(), 1);
    let (run_id, _) = started(&first.started[0]);
    service.settle(run_id, TurnOutcome::Completed { report: report() }, &harness.ctx()).unwrap();

    // The OS delivers the same wakeup twice, and a stale copy of the state replays it.
    let again = service.tick(&harness.ctx()).unwrap();
    assert!(again.started.is_empty());
    let mut stale = AutomationService::load(&harness.storage).unwrap();
    let slot_again = slot("auto_brief", START + i64::from(HOUR));
    assert!(matches!(stale.begin(&slot_again, &harness.ctx()).unwrap(), BeginOutcome::Duplicate { .. }));
    assert_eq!(harness.engine.stage_count(), 1);
}

#[test]
fn a_crash_between_staged_and_running_recovers_read_only_with_one_execution() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    // The steer takes effect but its receipt is lost and the follow-up probe gets no answer:
    // the ledger still says Staged when the process dies.
    harness.engine.lose_next_steer_receipt();
    harness.engine.unreachable_for(1);
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let (run_id, phase) = started(&outcome);
    let run_id = run_id.clone();
    assert_eq!(phase, &RunPhase::Staged);
    assert_eq!(harness.engine.execution_count(), 1);
    drop(service);

    let mut restarted = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(restarted.run(&run_id).unwrap().phase, RunPhase::Staged, "the ledger was written ahead");
    let (stages, steers, cancels, _) = harness.engine.calls();
    let recovered = restarted.recover_on_startup(&harness.ctx());
    assert_eq!(recovered.len(), 1);
    assert!(matches!(recovered[0].phase, RunPhase::Running { turn_id: Some(_), .. }));
    let (stages_after, steers_after, cancels_after, _) = harness.engine.calls();
    assert_eq!((stages_after, steers_after, cancels_after), (stages, steers, cancels), "recovery only probes");

    // A second restart, or a stale timer for the same slot, still executes nothing new.
    assert!(matches!(
        restarted.begin(&slot("auto_brief", START), &harness.ctx()).unwrap(),
        BeginOutcome::Duplicate { .. }
    ));
    harness.engine.finish(&restarted.run(&run_id).unwrap().staged.clone(), TurnOutcome::Completed { report: report() });
    let again = AutomationService::load(&harness.storage).unwrap().recover_on_startup(&harness.ctx());
    assert!(matches!(&again[0].phase, RunPhase::Succeeded { .. }));
    assert_eq!(harness.engine.stage_count(), 1);
    assert_eq!(harness.engine.execution_count(), 1);
}

#[test]
fn a_lost_staging_receipt_follows_the_admitted_item_and_never_stages_again() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.engine.script_stage(StageScript::LoseReceiptAdmitted);
    harness.engine.unreachable_for(1);
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let (run_id, phase) = started(&outcome);
    let run_id = run_id.clone();
    assert_eq!(phase, &RunPhase::PendingStage, "an unanswered probe leaves the run where the ledger says");
    assert_eq!(harness.engine.execution_count(), 0);

    let mut restarted = AutomationService::load(&harness.storage).unwrap();
    let recovered = restarted.recover_on_startup(&harness.ctx());
    assert_eq!(recovered[0].phase, RunPhase::Staged, "the admitted item is found by its staged reference");
    assert!(matches!(restarted.advance(&run_id, &harness.ctx()).unwrap(), RunPhase::Running { .. }));
    assert_eq!(harness.engine.stage_count(), 1);
    assert_eq!(harness.engine.execution_count(), 1);
    assert_eq!(restarted.advance(&run_id, &harness.ctx()), Err(DomainError::InvalidState));
}

#[test]
fn a_staging_that_never_arrived_is_reported_not_retried() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.engine.script_stage(StageScript::LoseReceiptNotAdmitted);
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    assert_eq!(started(&outcome).1, &RunPhase::Failed { reason: RunFailureReason::NotAdmitted });
    assert_eq!(harness.engine.stage_count(), 1);
    assert_eq!(harness.engine.execution_count(), 0);

    harness.engine.script_stage(StageScript::Refuse);
    harness.clock.advance_millis(HOUR);
    let refused = service.begin(&slot("auto_brief", START + i64::from(HOUR)), &harness.ctx()).unwrap();
    assert_eq!(started(&refused).1, &RunPhase::Failed { reason: RunFailureReason::EngineRefused });
    assert_eq!(harness.engine.stage_count(), 2);
}

#[test]
fn a_lost_steer_is_switched_once_more_on_the_probe() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.engine.ignore_next_steer();
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    // The probe after the lost steer reads the item still queued; it is switched again and the
    // item is probed once more, so the run is Running as soon as the second switch takes.
    let (run_id, phase) = started(&outcome);
    assert!(matches!(phase, RunPhase::Running { turn_id: Some(_), .. }), "{phase:?}");
    assert_eq!(harness.engine.steers.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(harness.engine.execution_count(), 1);
    let saved = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(&saved.run(run_id).unwrap().phase, phase, "Running is on disk without a restart");
    assert_eq!(harness.engine.stage_count(), 1);
}

#[test]
fn a_run_steered_after_recovery_is_running_at_once() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.engine.script_stage(StageScript::LoseReceiptAdmitted);
    harness.engine.unreachable_for(1);
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let run_id = started(&outcome).0.clone();
    assert_eq!(service.recover_on_startup(&harness.ctx())[0].phase, RunPhase::Staged);

    // Phase 2 from Staged: the first switch is lost, the second takes; the run is Running and
    // can be cancelled as a running turn.
    harness.engine.ignore_next_steer();
    assert!(matches!(service.advance(&run_id, &harness.ctx()).unwrap(), RunPhase::Running { turn_id: Some(_), .. }));
    assert!(matches!(service.snapshot().runs[0].phase, RunPhase::Running { .. }));
    assert_eq!(stopped(&mut service, &run_id, &harness), RunPhase::Cancelled);
    assert_eq!(harness.engine.execution_count(), 1);
}

#[test]
fn a_due_slot_whose_run_cannot_be_recorded_fires_on_the_next_tick() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let due = at(START + i64::from(HOUR));
    harness.clock.advance_millis(HOUR);
    harness.storage.fail_next_write(MutationFailure::definite(StorageFailure::StorageFull));
    assert!(matches!(service.tick(&harness.ctx()), Err(DomainError::Storage(StorageFailure::StorageFull))));
    assert_eq!(harness.engine.calls(), (0, 0, 0, 0), "nothing is staged without a recorded run");
    assert!(service.history(&automation("auto_brief")).is_empty());
    assert_eq!(service.task(&automation("auto_brief")).unwrap().next_due, Some(due), "the due slot is not consumed");

    // Storage recovers; the very next tick fires the same slot once.
    let report = service.tick(&harness.ctx()).unwrap();
    assert_eq!(report.started.len(), 1);
    let history = service.history(&automation("auto_brief"));
    assert_eq!((history.len(), history[0].slot, history[0].catch_up), (1, due, false));
    assert_eq!(service.task(&automation("auto_brief")).unwrap().next_due, Some(at(START + 2 * i64::from(HOUR))));
    assert_eq!(harness.engine.stage_count(), 1);
    let saved = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(saved.history(&automation("auto_brief")).len(), 1);
    assert!(service.tick(&harness.ctx()).unwrap().started.is_empty(), "the slot fires once");
}

/// What was due without an engine is on record at once, in the place of nothing else, and until its run starts.
#[test]
fn a_slot_that_got_no_engine_is_on_record_until_its_run_starts() {
    let not_started = RunPhase::Failed { reason: RunFailureReason::NotStarted };
    let reason = RunFailureReason::NotStarted;
    for (catch_up, late) in [(CatchUpPolicy::SkipMissed, 60_000), (CatchUpPolicy::RunOnceOnWake, 5 * 60_000)] {
        let harness = Harness::at(START);
        let mut service = service_with(&harness, hourly("auto_brief", catch_up));
        service.record_unstarted(harness.clock.now_utc(), reason, &harness.ctx()).unwrap();
        assert!(service.history(&automation("auto_brief")).is_empty(), "nothing is due yet");
        harness.clock.advance_millis(HOUR);
        let due = harness.clock.now_utc();
        // The engine takes long to fail; it was asked for in time.
        harness.clock.advance_millis(late);
        (0..2).for_each(|_| service.record_unstarted(due, reason, &harness.ctx()).unwrap());
        let service = &mut AutomationService::load(&harness.storage).unwrap();
        let history = service.history(&automation("auto_brief"));
        assert_eq!((history.len(), history[0].slot, history[0].started_at), (1, due, due));
        assert_eq!(history[0].phase, not_started);
        assert_eq!(service.task(&automation("auto_brief")).unwrap().next_due, Some(due), "it stays due");

        // A run that cannot be recorded leaves what is on record.
        harness.storage.fail_next_write(MutationFailure::definite(StorageFailure::StorageFull));
        assert!(service.tick(&harness.ctx()).is_err());
        assert_eq!(service.history(&automation("auto_brief"))[0].phase, not_started);
        assert_eq!(service.tick(&harness.ctx()).unwrap().started.len(), 1);
        let history = service.history(&automation("auto_brief"));
        assert_eq!((history.len(), history[0].slot), (1, due));
        assert!(matches!(history[0].phase, RunPhase::Running { .. }), "{:?}", history[0].phase);
        assert_eq!((harness.engine.stage_count(), service.take_ended().len()), (1, 0));
        // Nothing is left to say of a run that has begun.
        service.record_unstarted(due, reason, &harness.ctx()).unwrap();
        assert_eq!(service.history(&automation("auto_brief")).len(), 1);
    }
}

#[test]
fn a_slot_that_got_no_engine_is_over_once_its_task_does_not_make_up_for_it() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.clock.advance_millis(HOUR);
    service.record_unstarted(harness.clock.now_utc(), RunFailureReason::NotReady, &harness.ctx()).unwrap();
    assert!(service.take_ended().is_empty(), "it may still start");
    harness.clock.advance_millis(10 * 60_000);
    for ended in [1, 0] {
        assert!(service.tick(&harness.ctx()).unwrap().started.is_empty());
        assert_eq!(service.take_ended().len(), ended, "whoever tells the user hears of it once");
    }
    assert_eq!((service.history(&automation("auto_brief")).len(), harness.engine.stage_count()), (1, 0));
    // One nobody tried to start is no run.
    harness.clock.advance_millis(HOUR);
    service.tick(&harness.ctx()).unwrap();
    assert_eq!((service.history(&automation("auto_brief")).len(), service.take_ended().len()), (1, 0));
}

#[test]
fn a_waiting_run_whose_start_cannot_be_recorded_goes_on_waiting() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.clock.advance_millis(HOUR);
    let first = service.tick(&harness.ctx()).unwrap();
    let first_run = started(&first.started[0]).0.clone();
    harness.clock.advance_millis(HOUR);
    let waits = service.tick(&harness.ctx()).unwrap();
    let (waiting, phase) = started(&waits.started[0]);
    assert_eq!(phase, &RunPhase::Queued);
    service.settle(&first_run, TurnOutcome::Failed, &harness.ctx()).unwrap();

    harness.storage.fail_next_write(MutationFailure::definite(StorageFailure::Other));
    assert!(service.tick(&harness.ctx()).is_err());
    assert_eq!(service.run(waiting).unwrap().phase, RunPhase::Queued);
    assert_eq!(harness.engine.stage_count(), 1);

    let report = service.tick(&harness.ctx()).unwrap();
    assert_eq!(report.started.len(), 1);
    let run = service.run(waiting).unwrap();
    assert!(matches!(run.phase, RunPhase::Running { .. }) && run.slot == at(START + 2 * i64::from(HOUR)), "{run:?}");
    assert_eq!(harness.engine.stage_count(), 2);
}

#[test]
fn nothing_is_staged_when_the_run_cannot_be_recorded() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.storage.fail_next_write(MutationFailure::definite(StorageFailure::Other));
    assert!(matches!(
        service.begin(&slot("auto_brief", START), &harness.ctx()),
        Err(DomainError::Storage(StorageFailure::Other))
    ));
    assert_eq!(harness.engine.calls(), (0, 0, 0, 0));
    assert!(service.history(&automation("auto_brief")).is_empty());
}

#[test]
fn five_hours_of_sleep_with_run_once_on_wake_fire_once() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::RunOnceOnWake));
    // The lid closes, five slots pass, and on wake the OS delivers several timer wakeups.
    harness.clock.advance_millis(5 * HOUR + 10 * 60_000);
    let first = service.tick(&harness.ctx()).unwrap();
    let second = service.tick(&harness.ctx()).unwrap();
    service.apply(Command::Tick, &harness.ctx()).unwrap();
    assert_eq!(first.started.len(), 1);
    assert!(second.started.is_empty());
    assert_eq!(harness.engine.stage_count(), 1, "one catch-up run, not five");
    let history = service.history(&automation("auto_brief"));
    assert_eq!(history.len(), 1);
    assert!(history[0].catch_up);
    assert_eq!(history[0].slot, at(START + 5 * i64::from(HOUR)));
    assert_eq!(service.task(&automation("auto_brief")).unwrap().next_due, Some(at(START + 6 * i64::from(HOUR))));
}

#[test]
fn five_hours_of_sleep_with_skip_missed_start_nothing() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.clock.advance_millis(5 * HOUR + 10 * 60_000);
    let report = service.tick(&harness.ctx()).unwrap();
    assert!(report.started.is_empty());
    assert_eq!(report.skipped_missed, 5);
    assert_eq!(harness.engine.calls(), (0, 0, 0, 0));
}

/// The slots of a task that come while its run waits are that run.
#[test]
fn a_task_waits_in_line_once() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.clock.advance_millis(HOUR);
    let first = started(&service.tick(&harness.ctx()).unwrap().started[0]).0.clone();
    harness.clock.advance_millis(HOUR);
    let second = started(&service.tick(&harness.ctx()).unwrap().started[0]).0.clone();
    harness.clock.advance_millis(HOUR);
    let merged = BeginOutcome::Duplicate { run_id: second.clone(), phase: RunPhase::Queued };
    assert_eq!(service.tick(&harness.ctx()).unwrap().started, std::slice::from_ref(&merged));
    assert_eq!((service.snapshot().runs.len(), harness.engine.stage_count()), (2, 1));

    service.apply(Command::RunSettled { run: first, outcome: TurnOutcome::Failed }, &harness.ctx()).unwrap();
    assert_eq!(service.run_now(&automation("auto_brief"), &harness.ctx()), Ok(merged), "it is the next one anyway");
    let report = service.tick(&harness.ctx()).unwrap();
    assert_eq!((report.started.len(), started(&report.started[0]).0), (1, &second));
    assert_eq!((service.snapshot().runs.len(), harness.engine.stage_count()), (2, 2));
}

/// Whichever task they are of, in the order they came: each finds what the one before it left.
#[test]
fn runs_begin_one_after_the_other() {
    let harness = Harness::at(START);
    let mut service = AutomationService::load(&harness.storage).unwrap();
    // The last of the list is due first.
    for (id, every_minutes) in [("auto_c", 60), ("auto_a", 65), ("auto_b", 30)] {
        let schedule = ScheduleSpec::Interval { every_minutes };
        let task = AutomationTask { schedule, ..hourly(id, CatchUpPolicy::RunOnceOnWake) };
        service.upsert_task(task, &harness.ctx()).unwrap();
    }
    harness.clock.advance_millis(HOUR + 10 * 60_000);
    let begun = service.tick(&harness.ctx()).unwrap().started;
    let phases: Vec<_> = begun.iter().map(|outcome| started(outcome).1.clone()).collect();
    assert!(matches!(phases[0], RunPhase::Running { .. }) && phases[1..] == [RunPhase::Queued, RunPhase::Queued]);
    for next in ["auto_b", "auto_c", "auto_a"] {
        let runs = service.snapshot().runs;
        let [at_work] = runs.iter().filter(|run| run.phase.is_sent()).collect::<Vec<_>>().try_into().unwrap();
        assert_eq!(at_work.automation, automation(next));
        harness.engine.finish(&at_work.staged, TurnOutcome::Failed);
        service.follow(&BTreeSet::new(), &harness.ctx());
        service.tick(&harness.ctx()).unwrap();
    }
    assert_eq!(harness.engine.execution_count(), 3);
}

/// The turn of `run` is over, and something it started in the cloud is not.
fn only_waits_for_the_cloud(service: &mut AutomationService, run: &AutomationRunId, harness: &Harness) {
    let staged = service.run(run).unwrap().staged.clone();
    let job = LinkedCloudJob { job: CloudJobId::new("job_1").unwrap(), state: CloudJobState::Running, steps: None };
    service.record_cloud_job(&staged.session_id, job, &harness.ctx()).unwrap();
    harness.engine.finish(&staged, TurnOutcome::Completed { report: report() });
}

/// A run whose turn is over waits for what it started in the cloud. The others wait with it as long as its task
/// lets a run work, and no longer; it goes on waiting for itself.
#[test]
fn a_run_that_only_waits_for_the_cloud_holds_the_others_up_no_longer_than_it_may_work() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    let second = AutomationTask { id: automation("auto_second"), enabled: false, ..brief() };
    service.upsert_task(second, &harness.ctx()).unwrap();
    let run = started(&service.run_now(&brief().id, &harness.ctx()).unwrap()).0.clone();
    only_waits_for_the_cloud(&mut service, &run, &harness);
    let waits = started(&service.run_now(&automation("auto_second"), &harness.ctx()).unwrap()).0.clone();
    let mut goes_on = |after: u32| {
        harness.clock.advance_millis(after);
        service.follow(&BTreeSet::new(), &harness.ctx());
        service.tick(&harness.ctx()).unwrap();
        (service.run(&run).unwrap().phase.is_sent(), service.run(&waits).unwrap().phase.is_sent())
    };
    assert_eq!(goes_on(LIMIT - 1), (true, false));
    assert_eq!(goes_on(1), (true, true));
}

#[test]
fn opening_a_report_reads_the_ledger_and_dispatches_nothing() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let run_id = started(&outcome).0.clone();
    assert_eq!(service.open_report(&run_id), Err(DomainError::NoReport));
    service.settle(&run_id, TurnOutcome::Completed { report: report() }, &harness.ctx()).unwrap();

    let calls = harness.engine.calls();
    let reloaded = AutomationService::load(&harness.storage).unwrap();
    for _ in 0..3 {
        assert_eq!(reloaded.open_report(&run_id), Ok(&report()));
    }
    assert_eq!(harness.engine.calls(), calls, "0 engine dispatches");
    assert_eq!(harness.engine.stage_count(), 1);
    assert_eq!(
        reloaded.open_report(&run_id_for(&automation("auto_brief"), at(1)).unwrap()),
        Err(DomainError::UnknownRun)
    );
}

#[test]
fn a_moderation_block_is_a_distinct_failure() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let run_id = started(&outcome).0.clone();
    let phase = service.settle(&run_id, TurnOutcome::BlockedByModeration, &harness.ctx()).unwrap();
    assert_eq!(phase, RunPhase::Failed { reason: RunFailureReason::BlockedByModeration });
    assert_eq!(service.settle(&run_id, TurnOutcome::Failed, &harness.ctx()), Err(DomainError::InvalidState));
}

/// It counts from the moment the user wanted it, also in the process that follows, and wins over the step that
/// would begin the run.
#[test]
fn the_wish_to_stop_a_run_outlasts_whoever_does_not_answer() {
    for is_staged in [true, false] {
        let harness = Harness::at(START);
        let mut service = service_with(&harness, brief());
        if is_staged {
            harness.engine.script_stage(StageScript::LoseReceiptAdmitted);
            harness.engine.unreachable_for(1);
        }
        let run = started(&service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap()).0.clone();
        harness.engine.lose_next_cancel();
        assert!(!stopped(&mut service, &run, &harness).is_terminal());
        let mut service = AutomationService::load(&harness.storage).unwrap();
        assert!(service.run(&run).unwrap().stop_wanted);
        assert!(!service.recover_on_startup(&harness.ctx())[0].phase.is_terminal());
        assert_eq!(harness.engine.cancels.load(Ordering::SeqCst), 1, "a start only looks");
        if is_staged {
            assert_eq!(service.advance(&run, &harness.ctx()), Ok(RunPhase::Staged), "it does not begin any more");
        }
        service.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!(service.run(&run).unwrap().phase, RunPhase::Cancelled);
        assert_eq!(harness.engine.execution_count(), usize::from(!is_staged));
    }
}

#[test]
fn cancelling_stops_the_turn_and_reads_the_outcome() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let run_id = started(&outcome).0.clone();
    assert_eq!(stopped(&mut service, &run_id, &harness), RunPhase::Cancelled);
    assert_eq!(service.stop(&run_id, &harness.ctx()), Err(DomainError::InvalidState));
    assert_eq!(harness.engine.cancels.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn run_now_is_refused_while_a_run_is_active() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let outcome = service.run_now(&automation("auto_brief"), &harness.ctx()).unwrap();
    assert_eq!(started(&outcome).0, &run_id_for(&automation("auto_brief"), harness.clock.now_utc()).unwrap());
    assert_eq!(service.run_now(&automation("auto_brief"), &harness.ctx()), Err(DomainError::AlreadyRunning));
    assert_eq!(service.run_now(&automation("auto_missing"), &harness.ctx()), Err(DomainError::UnknownAutomation));
}

#[test]
fn disabling_clears_the_schedule_and_enabling_skips_the_gap() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::RunOnceOnWake));
    service.apply(Command::SetEnabled { id: automation("auto_brief"), enabled: false }, &harness.ctx()).unwrap();
    assert_eq!(service.task(&automation("auto_brief")).unwrap().next_due, None);
    harness.clock.advance_millis(3 * HOUR + 1);
    assert!(service.tick(&harness.ctx()).unwrap().started.is_empty());
    service.set_enabled(&automation("auto_brief"), true, &harness.ctx()).unwrap();
    assert_eq!(service.task(&automation("auto_brief")).unwrap().next_due, Some(at(START + 4 * i64::from(HOUR))));
    assert!(service.tick(&harness.ctx()).unwrap().started.is_empty(), "the gap is not caught up");
    assert_eq!(
        service.set_enabled(&automation("auto_missing"), true, &harness.ctx()),
        Err(DomainError::UnknownAutomation)
    );
}

#[test]
fn an_invalid_schedule_is_refused_on_save() {
    let harness = Harness::at(START);
    let mut service = AutomationService::load(&harness.storage).unwrap();
    let mut task = hourly("auto_brief", CatchUpPolicy::SkipMissed);
    task.schedule = ScheduleSpec::Interval { every_minutes: 0 };
    assert_eq!(service.upsert_task(task, &harness.ctx()), Err(DomainError::InvalidSchedule));
    assert!(harness.storage.get().is_none());
}

#[test]
fn an_unreadable_state_file_is_refused_and_left_untouched() {
    let harness = Harness::at(START);
    harness.storage.put(b"{ not json");
    assert_eq!(AutomationService::load(&harness.storage), Err(DomainError::CorruptState));
    assert_eq!(harness.storage.get().as_deref(), Some(&b"{ not json"[..]));
    harness.storage.put(br#"{"schemaVersion":2,"tasks":[],"runs":[]}"#);
    assert_eq!(AutomationService::load(&harness.storage), Err(DomainError::CorruptState));
}

#[test]
fn a_state_write_failure_after_staging_is_remembered_and_flushed() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let run_id = started(&outcome).0.clone();
    harness.storage.fail_next_write(MutationFailure::definite(StorageFailure::Other));
    service.settle(&run_id, TurnOutcome::Failed, &harness.ctx()).unwrap();
    assert!(service.snapshot().unsaved);
    service.flush(&harness.ctx()).unwrap();
    assert!(!service.snapshot().unsaved);
    let reloaded = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(reloaded.run(&run_id).unwrap().phase, RunPhase::Failed { reason: RunFailureReason::TurnFailed });
    assert!(reloaded.snapshot().staged().is_empty());
}

#[test]
fn history_keeps_the_latest_runs_per_automation() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let total = i64::try_from(crate::runner::MAX_HISTORY_PER_AUTOMATION).unwrap() + 3;
    for index in 0..total {
        let outcome = service.begin(&slot("auto_brief", START + index), &harness.ctx()).unwrap();
        let run_id = started(&outcome).0.clone();
        service.settle(&run_id, TurnOutcome::Failed, &harness.ctx()).unwrap();
    }
    let history = service.history(&automation("auto_brief"));
    assert_eq!(history.len(), crate::runner::MAX_HISTORY_PER_AUTOMATION);
    assert_eq!(history[0].slot, UtcTimestamp::from_epoch_millis(START + 3));
}

fn job(id: &str) -> CloudJobId {
    CloudJobId::new(id).unwrap()
}

fn reported(id: &str, state: CloudJobState) -> LinkedCloudJob {
    LinkedCloudJob { job: job(id), state, steps: None }
}

#[test]
fn following_reads_each_end_by_the_original_ids_and_sends_nothing_again() {
    for (outcome, end) in [
        (TurnOutcome::Completed { report: report() }, RunPhase::Succeeded { report: report() }),
        (TurnOutcome::Failed, RunPhase::Failed { reason: RunFailureReason::TurnFailed }),
        (TurnOutcome::BlockedByModeration, RunPhase::Failed { reason: RunFailureReason::BlockedByModeration }),
        (TurnOutcome::Cancelled, RunPhase::Cancelled),
        (TurnOutcome::CutOff, RunPhase::Failed { reason: RunFailureReason::EngineGone }),
    ] {
        let harness = Harness::at(START);
        let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
        let begun = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
        let run_id = started(&begun).0.clone();
        let (stages, steers, cancels, _) = harness.engine.calls();

        let running = service.follow(&BTreeSet::new(), &harness.ctx());
        assert!(matches!(running[0].phase, RunPhase::Running { .. }), "{:?}", running[0].phase);
        harness.engine.unreachable_for(1);
        let unknown = service.follow(&BTreeSet::new(), &harness.ctx());
        assert!(matches!(unknown[0].phase, RunPhase::Running { .. }), "no answer is no end");
        harness.engine.finish(&service.run(&run_id).unwrap().staged.clone(), outcome);
        let ended = service.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!((&ended[0].run_id, &ended[0].phase), (&run_id, &end));
        assert!(!service.has_unfinished());

        let after = harness.engine.calls();
        assert_eq!((after.0, after.1, after.2), (stages, steers, cancels), "following only looks up");
        assert!(service.follow(&BTreeSet::new(), &harness.ctx()).is_empty(), "an ended run is not looked up again");
        assert_eq!(harness.engine.calls(), after);
    }
}

#[test]
fn following_completes_a_run_a_crash_left_staged_with_one_execution() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.engine.script_stage(StageScript::LoseReceiptAdmitted);
    harness.engine.unreachable_for(1);
    let run_id = started(&service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap()).0.clone();
    drop(service);

    let mut restarted = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(restarted.recover_on_startup(&harness.ctx())[0].phase, RunPhase::Staged);
    assert_eq!(harness.engine.execution_count(), 0, "the start itself only looks up");
    for _ in 0..3 {
        let followed = restarted.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!(followed[0].run_id, run_id);
        assert!(matches!(followed[0].phase, RunPhase::Running { .. }), "{:?}", followed[0].phase);
    }
    assert_eq!((harness.engine.stage_count(), harness.engine.execution_count()), (1, 1));
}

#[test]
fn a_staged_run_is_only_steered_again_when_the_engine_says_it_still_waits() {
    // `took`: the first switch took effect and its receipt was lost; otherwise it never arrived.
    for took in [true, false] {
        let harness = Harness::at(START);
        let ctx = harness.ctx();
        let none = BTreeSet::new();
        let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
        if took {
            harness.engine.lose_next_steer_receipt();
        } else {
            harness.engine.ignore_next_steer();
        }
        harness.engine.unreachable_for(1);
        let begun = service.begin(&slot("auto_brief", START), &ctx).unwrap();
        let run_id = started(&begun).0.clone();
        assert_eq!(started(&begun).1, &RunPhase::Staged);
        let (stages, steers, cancels, _) = harness.engine.calls();
        assert_eq!((stages, steers, cancels), (1, 1, 0));

        // Nobody knows whether the switch took, however often the engine does not answer.
        harness.engine.unreachable_for(4);
        for _ in 0..3 {
            assert_eq!(service.follow(&none, &ctx)[0].phase, RunPhase::Staged, "nothing new is known");
        }
        assert_eq!(service.advance(&run_id, &ctx).unwrap(), RunPhase::Staged);
        let (stages_after, steers_after, cancels_after, _) = harness.engine.calls();
        assert_eq!(
            (stages_after, steers_after, cancels_after),
            (stages, steers, cancels),
            "0 writes without an answer"
        );

        // The engine answers: only an item it still has queued is switched.
        let phase = service.follow(&none, &ctx)[0].phase.clone();
        assert!(matches!(phase, RunPhase::Running { turn_id: Some(_), .. }), "{phase:?}");
        assert_eq!(harness.engine.calls().1, if took { steers } else { steers + 1 });
        assert_eq!((harness.engine.stage_count(), harness.engine.execution_count()), (1, 1));
    }
}

#[test]
fn what_is_due_is_known_before_an_engine_is_asked_for() {
    let harness = Harness::at(START);
    let ctx = harness.ctx();
    let due = |service: &AutomationService| service.due_at(&harness.clock, &harness.zone);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    assert_eq!(due(&service), DueWork::Nothing);
    harness.clock.advance_millis(HOUR);
    assert_eq!(due(&service), DueWork::Start);
    let run_id = started(&service.tick(&ctx).unwrap().started[0]).0.clone();
    assert_eq!(due(&service), DueWork::Nothing, "the slot is used up");

    harness.clock.advance_millis(HOUR);
    assert_eq!(due(&service), DueWork::Passed, "it only takes its place behind the active run");
    assert_eq!(started(&service.tick(&ctx).unwrap().started[0]).1, &RunPhase::Queued);
    assert_eq!(due(&service), DueWork::Waits);
    service.settle(&run_id, TurnOutcome::Failed, &ctx).unwrap();
    assert_eq!(due(&service), DueWork::Start, "it is its turn");
    assert_eq!(service.tick(&ctx).unwrap().started.len(), 1);

    harness.clock.advance_millis(5 * HOUR);
    service.set_enabled(&automation("auto_brief"), false, &ctx).unwrap();
    assert_eq!(due(&service), DueWork::Nothing, "a task that is off is never due");
}

#[test]
fn a_completed_turn_is_not_the_end_while_its_cloud_job_goes_on() {
    let harness = Harness::at(START);
    let ctx = harness.ctx();
    let none = BTreeSet::new();
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let run_id = started(&service.begin(&slot("auto_brief", START), &ctx).unwrap()).0.clone();
    let staged = service.run(&run_id).unwrap().staged.clone();
    let session = &staged.session_id;
    assert!(service.record_cloud_job(session, reported("job_7", CloudJobState::Queued), &ctx).unwrap());

    // The turn is over, and all the cloud said is that it accepted the job.
    harness.engine.finish(&staged, TurnOutcome::Completed { report: report() });
    assert!(matches!(service.follow(&none, &ctx)[0].phase, RunPhase::Running { turn_id: Some(_), .. }));
    let told = service.settle(&run_id, TurnOutcome::Completed { report: report() }, &ctx).unwrap();
    assert!(matches!(told, RunPhase::Running { turn_id: Some(_), .. }), "{told:?}");
    let restarted = AutomationService::load(&harness.storage).unwrap().recover_on_startup(&ctx);
    assert!(matches!(restarted[0].phase, RunPhase::Running { .. }), "the link outlives a restart");
    assert_eq!(service.partition_awaited_cloud_jobs(None, None).1, [job("job_7")]);

    let steps = Some(CloudJobSteps { completed: 2, total: 5 });
    let running = LinkedCloudJob { steps, ..reported("job_7", CloudJobState::Running) };
    assert!(service.record_cloud_job(session, running.clone(), &ctx).unwrap());
    assert!(!service.record_cloud_job(session, running.clone(), &ctx).unwrap(), "nothing new");
    assert_eq!(service.run(&run_id).unwrap().cloud_jobs, [running]);

    // The job fails: the run is as its turn ended, and the job says that it failed for good.
    assert!(service.record_cloud_job(session, reported("job_7", CloudJobState::Failed), &ctx).unwrap());
    assert!(!service.record_cloud_job(session, reported("job_7", CloudJobState::Running), &ctx).unwrap(), "too late");
    assert_eq!(
        service.follow(&BTreeSet::from([job("job_7")]), &ctx)[0].phase,
        RunPhase::Succeeded { report: report() }
    );
    assert_eq!(service.run(&run_id).unwrap().cloud_jobs, [reported("job_7", CloudJobState::Failed)]);
    assert_eq!(harness.engine.execution_count(), 1);

    let stranger = SessionId::new("ses_chat").unwrap();
    assert!(!service.record_cloud_job(&stranger, reported("job_8", CloudJobState::Queued), &ctx).unwrap());
}

/// A run that began `job_7`, which still runs, and whose turn is over.
fn left_with_its_job(harness: &Harness) -> (AutomationService, StagedPromptRef) {
    let mut service = service_with(harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let run_id = started(&service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap()).0.clone();
    let staged = service.run(&run_id).unwrap().staged.clone();
    service.record_cloud_job(&staged.session_id, reported("job_7", CloudJobState::Running), &harness.ctx()).unwrap();
    harness.engine.finish(&staged, TurnOutcome::Completed { report: report() });
    (service, staged)
}

/// What the job made is fetched, and the chat of the run goes on with it as every chat does. The run is over once that
/// is, and what it answered then is its answer. Whoever is told what is still on its way has the job among it as long as
/// its chat did not go on, also after a restart.
#[test]
fn a_run_goes_on_with_what_its_cloud_job_made_and_is_over_after_that() {
    for end in [CloudJobState::Completed, CloudJobState::Failed] {
        let harness = Harness::at(START);
        let (mut service, staged) = left_with_its_job(&harness);
        service.follow(&BTreeSet::new(), &harness.ctx());
        service.record_cloud_job(&staged.session_id, reported("job_7", end), &harness.ctx()).unwrap();
        let account = AccountId::new("acct_a").unwrap();
        let on_its_way = [(job("job_7"), account.clone())];
        let awaited =
            |service: &AutomationService, books| service.partition_awaited_cloud_jobs(Some(books), Some(&account));
        for is_restarted in [false, true] {
            if is_restarted {
                service = AutomationService::load(&harness.storage).unwrap();
                service.recover_on_startup(&harness.ctx());
            }
            let (gone, asked) = awaited(&service, &on_its_way);
            assert_eq!((gone.len(), asked.len()), (0, 0), "the cloud has said all it can");
            service.follow(&gone, &harness.ctx());
            assert!(service.run(&staged.run_id).unwrap().phase.is_sent());
            assert!(service.goes_on(&staged.run_id));
            assert_eq!(service.run_in(&staged.session_id), Some(&staged.run_id));
            assert_eq!(harness.engine.unattended(), std::slice::from_ref(&staged), "nobody attends that either");
        }

        // The engine has it: the same turn goes on.
        harness.engine.goes_on(&staged);
        let (gone, _) = awaited(&service, &[]);
        service.follow(&gone, &harness.ctx());
        let run = service.run(&staged.run_id).unwrap();
        assert_eq!((run.stage(), run.phase.is_terminal()), (RunStage::Works, false));
        let said = PreviewResourceRef::RichBlock {
            message_id: MessageId::new("msg_later").unwrap(),
            part_id: PartId::new("msg_later:text:0").unwrap(),
        };
        harness.engine.finish(&staged, TurnOutcome::Completed { report: said.clone() });
        service.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!(service.run(&staged.run_id).unwrap().phase, RunPhase::Succeeded { report: said });
        assert!(!service.goes_on(&staged.run_id), "what comes for it now comes too late");
        assert_eq!(service.run_in(&staged.session_id), None, "whoever goes on in its chat now reads it");
        assert!(!service.goes_on(&AutomationRunId::new("run_not_on_record").unwrap()));
    }
}

/// While only what the cloud made is waited for, the others wait no longer than the run may work.
#[test]
fn a_run_that_waits_for_what_its_job_made_holds_the_others_up_no_longer_than_it_may_work() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    let second = AutomationTask { id: automation("auto_second"), enabled: false, ..brief() };
    service.upsert_task(second, &harness.ctx()).unwrap();
    let run = started(&service.run_now(&brief().id, &harness.ctx()).unwrap()).0.clone();
    only_waits_for_the_cloud(&mut service, &run, &harness);
    let session = service.run(&run).unwrap().staged.session_id.clone();
    service.record_cloud_job(&session, reported("job_1", CloudJobState::Completed), &harness.ctx()).unwrap();
    let waits = started(&service.run_now(&automation("auto_second"), &harness.ctx()).unwrap()).0.clone();
    for (after, is_sent) in [(LIMIT - 1, false), (1, true)] {
        harness.clock.advance_millis(after);
        service.follow(&BTreeSet::new(), &harness.ctx());
        service.tick(&harness.ctx()).unwrap();
        assert_eq!(service.run(&waits).unwrap().phase.is_sent(), is_sent);
    }
    assert!(service.run(&run).unwrap().phase.is_sent());
}

#[test]
fn a_run_stops_waiting_for_a_cloud_job_that_is_abandoned() {
    let harness = Harness::at(START);
    let (mut service, staged) = left_with_its_job(&harness);
    let end = service.follow(&BTreeSet::from([job("job_7")]), &harness.ctx())[0].phase.clone();
    assert_eq!(end, RunPhase::Succeeded { report: report() });
    // That is no end of the job itself.
    assert_eq!(service.run(&staged.run_id).unwrap().cloud_jobs[0].state, CloudJobState::Running);
}

/// The user stops a run of which only its cloud job is left: that one is to end as well, and the run has not
/// before the cloud said so. The others wait for it no longer, and nobody interrupts its chat meanwhile.
#[test]
fn a_stopped_run_has_ended_once_its_cloud_jobs_have() {
    for (end, expected) in [
        (Some(CloudJobState::Cancelled), RunPhase::Cancelled),
        // It was quicker, and what it made is there.
        (Some(CloudJobState::Completed), RunPhase::Succeeded { report: report() }),
        // Nobody can say it any more, as after a change of the account.
        (None, RunPhase::Cancelled),
    ] {
        let harness = Harness::at(START);
        let (mut service, staged) = left_with_its_job(&harness);
        assert_eq!(service.unwanted_cloud_jobs().count(), 0);
        let second = AutomationTask { id: automation("auto_second"), enabled: false, ..brief() };
        service.upsert_task(second, &harness.ctx()).unwrap();
        let next = started(&service.run_now(&automation("auto_second"), &harness.ctx()).unwrap()).0.clone();

        assert!(!stopped(&mut service, &staged.run_id, &harness).is_terminal());
        assert_eq!(service.unwanted_cloud_jobs().collect::<Vec<_>>(), [&job("job_7")]);
        assert_eq!(harness.engine.cancels.load(Ordering::SeqCst), 0, "its turn is over");
        service.tick(&harness.ctx()).unwrap();
        assert!(service.run(&next).unwrap().phase.is_sent(), "the next one begins");

        let abandoned = if let Some(end) = end {
            service.record_cloud_job(&staged.session_id, reported("job_7", end), &harness.ctx()).unwrap();
            // It does not go on with that, so nothing of it is waited for.
            assert!(!service.goes_on(&staged.run_id));
            BTreeSet::new()
        } else {
            BTreeSet::from([job("job_7")])
        };
        service.follow(&abandoned, &harness.ctx());
        assert_eq!(service.run(&staged.run_id).unwrap().phase, expected);
    }
}

// ── nobody attends a run ────────────────────────────────────────────────────────────────────────

fn brief() -> AutomationTask {
    hourly("auto_brief", CatchUpPolicy::SkipMissed)
}

#[test]
fn an_engine_that_does_not_confirm_a_run_as_unattended_gets_none_and_the_slot_stays_due() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    harness.clock.advance_millis(HOUR);
    harness.engine.confirm_none_of_the_next(1);
    assert_eq!(service.tick(&harness.ctx()).unwrap_err(), DomainError::UnattendedUnconfirmed);
    assert_eq!((service.snapshot().runs, harness.engine.calls()), (Vec::new(), (0, 0, 0, 0)), "nothing was sent");
    assert_eq!(harness.engine.unattended(), []);

    assert_eq!(service.tick(&harness.ctx()).unwrap().started.len(), 1);
    assert_eq!((service.snapshot().runs.len(), harness.engine.execution_count()), (1, 1));
}

/// The engine is at work and still has a permission the user took back. A slot that comes due is not lost,
/// however long that takes, and its run is on record while it waits.
#[test]
fn a_run_waits_on_record_until_an_engine_without_what_was_taken_back_takes_it() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    harness.engine.has_taken_back.store(true, Ordering::SeqCst);
    harness.clock.advance_millis(HOUR);
    assert_eq!(service.due_at(&harness.clock, &harness.zone), DueWork::Start);
    let report = service.tick(&harness.ctx()).unwrap();
    let [begun] = report.started.as_slice() else { panic!("{report:?}") };
    let (run_id, phase) = started(begun);
    assert_eq!((phase, service.due_at(&harness.clock, &harness.zone)), (&RunPhase::WaitsForEngine, DueWork::Waits));
    let due_at = harness.clock.now_utc();

    // A slot that comes due meanwhile starts no second run, and asking again writes nothing.
    harness.clock.advance_millis(HOUR);
    assert_eq!(service.due_at(&harness.clock, &harness.zone), DueWork::Waits);
    let merged = BeginOutcome::Duplicate { run_id: run_id.clone(), phase: RunPhase::WaitsForEngine };
    assert_eq!(service.tick(&harness.ctx()).unwrap().started, std::slice::from_ref(&merged));
    harness.storage.fail_next_write(MutationFailure::definite(StorageFailure::StorageFull));
    assert_eq!(service.tick(&harness.ctx()), Ok(TickReport::default()));
    assert!(harness.storage.was_left_alone());
    assert_eq!(service.run_now(&brief().id, &harness.ctx()), Ok(merged));
    assert_eq!(service.follow(&BTreeSet::new(), &harness.ctx()), []);
    assert_eq!((harness.engine.calls(), harness.engine.unattended()), ((0, 0, 0, 0), Vec::new()));

    // The application was closed and opened again as well.
    let mut service = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(service.recover_on_startup(&harness.ctx()), []);
    harness.engine.restart();
    let report = service.tick(&harness.ctx()).unwrap();
    assert_eq!(started(&report.started[0]).0, run_id);
    let run = service.run(run_id).unwrap();
    assert!(matches!(run.phase, RunPhase::Running { .. }) && run.waited_for_engine, "{run:?}");
    assert_eq!((run.slot, run.started_at), (due_at, harness.clock.now_utc()));
    assert_eq!((harness.engine.execution_count(), service.snapshot().runs.len()), (1, 1));
    assert_eq!(harness.engine.unattended(), std::slice::from_ref(&run.staged));
}

/// The user took the permission back while the engine was asked about the run. That is on record at once, and it
/// stays one run: it waits in the place of that record, and begins there.
#[test]
fn a_run_begins_in_the_place_of_the_record_that_it_could_not() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    harness.clock.advance_millis(HOUR);
    harness.engine.confirm_none_of_the_next(1);
    assert_eq!(service.tick(&harness.ctx()), Err(DomainError::UnattendedUnconfirmed));
    harness.engine.has_taken_back.store(true, Ordering::SeqCst);
    let (due_at, reason) = (harness.clock.now_utc(), RunFailureReason::NotReady);
    service.record_unstarted(due_at, reason, &harness.ctx()).unwrap();
    let only = |service: &AutomationService| {
        let [run] = service.snapshot().runs.try_into().unwrap();
        run
    };
    let record = only(&service);
    assert_eq!((record.phase, record.was_accepted), (RunPhase::Failed { reason }, false));
    assert_eq!(service.due_at(&harness.clock, &harness.zone), DueWork::Start, "its slot stays due");

    harness.clock.advance_millis(60_000);
    service.tick(&harness.ctx()).unwrap();
    let waits = only(&service);
    assert_eq!((&waits.phase, &waits.run_id), (&RunPhase::WaitsForEngine, &record.run_id));
    harness.engine.restart();
    service.tick(&harness.ctx()).unwrap();
    let runs = only(&service);
    assert!(matches!(runs.phase, RunPhase::Running { .. }) && runs.was_accepted, "{runs:?}");
    assert_eq!((runs.slot, harness.engine.execution_count()), (due_at, 1));
}

#[test]
fn a_run_that_waits_can_be_cancelled_and_one_nobody_confirms_goes_on_waiting() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    harness.engine.has_taken_back.store(true, Ordering::SeqCst);
    let begin = |service: &mut AutomationService| {
        harness.clock.advance_millis(60_000);
        started(&service.run_now(&brief().id, &harness.ctx()).unwrap()).0.clone()
    };
    let run = begin(&mut service);
    assert_eq!(service.stop(&run, &harness.ctx()), Ok(RunPhase::Cancelled));
    // What waits for its turn does not outlive the switch.
    let run = begin(&mut service);
    service.set_enabled(&brief().id, false, &harness.ctx()).unwrap();
    assert_eq!(service.run(&run).unwrap().phase, RunPhase::Cancelled);
    let run = begin(&mut service);
    harness.storage.fail_next_write(MutationFailure::definite(StorageFailure::StorageFull));
    service.set_paused(true, &harness.ctx()).unwrap_err();
    assert_eq!(service.run(&run).unwrap().phase, RunPhase::WaitsForEngine, "nothing was paused");
    service.set_paused(true, &harness.ctx()).unwrap();
    assert_eq!(service.run(&run).unwrap().phase, RunPhase::Cancelled);
    assert!(!service.run(&run).unwrap().was_accepted);
    service.set_paused(false, &harness.ctx()).unwrap();
    let run = begin(&mut service);
    harness.engine.restart();
    harness.engine.confirm_none_of_the_next(1);
    assert_eq!(service.tick(&harness.ctx()), Err(DomainError::UnattendedUnconfirmed));
    assert_eq!(service.run(&run).unwrap().phase, RunPhase::WaitsForEngine);
    assert_eq!(harness.engine.calls(), (0, 0, 0, 0), "nobody was asked about any");
    service.tick(&harness.ctx()).unwrap();
    assert_eq!(harness.engine.execution_count(), 1);

    harness.engine.finish(&service.run(&run).unwrap().staged.clone(), TurnOutcome::Cancelled);
    service.follow(&BTreeSet::new(), &harness.ctx());
    harness.engine.has_taken_back.store(true, Ordering::SeqCst);
    begin(&mut service);
    service.delete_task(&brief().id, &harness.ctx()).unwrap();
    assert_eq!(service.snapshot().runs, [], "nothing is left to stop");
}

/// It was sent before the user took the permission back, and its turn has not begun.
#[test]
fn a_staged_run_is_steered_on_no_engine_that_has_what_was_taken_back() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    let ctx = harness.ctx();
    let slot = slot("auto_brief", START + 1);
    harness.engine.end_before_next_steer(1);
    let run = started(&service.begin(&slot, &ctx).unwrap()).0.clone();
    assert_eq!(service.run(&run).unwrap().phase, RunPhase::Staged);
    harness.engine.has_taken_back.store(true, Ordering::SeqCst);
    service.follow(&BTreeSet::new(), &ctx);
    assert_eq!((service.run(&run).unwrap().phase.clone(), harness.engine.execution_count()), (RunPhase::Staged, 0));
    harness.engine.restart();
    service.follow(&BTreeSet::new(), &ctx);
    assert_eq!(harness.engine.execution_count(), 1);
}

#[test]
fn a_run_is_unattended_from_before_its_turn_until_it_ended() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    let second = AutomationTask { id: automation("auto_second"), ..brief() };
    service.upsert_task(second, &harness.ctx()).unwrap();
    let runs = ["auto_brief", "auto_second"].map(|id| {
        let run = started(&service.begin(&slot(id, START), &harness.ctx()).unwrap()).0.clone();
        if id == "auto_brief" {
            only_waits_for_the_cloud(&mut service, &run, &harness);
            harness.clock.advance_millis(LIMIT);
            service.follow(&BTreeSet::new(), &harness.ctx());
        }
        service.run(&run).unwrap().staged.clone()
    });
    assert_eq!(harness.engine.unattended(), runs, "the list is whole, never one run alone");
    assert_eq!(harness.engine.execution_count(), 2);

    let ended = LinkedCloudJob { job: job("job_1"), state: CloudJobState::Failed, steps: None };
    service.record_cloud_job(&runs[0].session_id, ended, &harness.ctx()).unwrap();
    service.follow(&BTreeSet::new(), &harness.ctx());
    assert_eq!(harness.engine.unattended(), runs, "its chat goes on with that, and nobody attends it");
    service.follow(&BTreeSet::from([job("job_1")]), &harness.ctx());
    assert_eq!(harness.engine.unattended(), [runs[1].clone()]);
    stopped(&mut service, &runs[1].run_id, &harness);
    assert_eq!(harness.engine.unattended(), []);
}

/// AC-11: a run works in the project its task was made in, also after a change of the task and a restart.
#[test]
fn a_run_works_in_the_project_its_task_was_made_in_and_the_engine_hears_where_before_the_run_is_sent() {
    let project = CanonicalDirectory::new("/work/project-b").unwrap();
    let harness = Harness::at(START);
    let mut service = service_with(&harness, AutomationTask { id: automation("auto_anywhere"), ..brief() });
    service.upsert_task_in(brief(), Some(project.clone()), TaskOptions::default(), &harness.ctx()).unwrap();
    service.upsert_task(AutomationTask { name: String::from("evening"), ..brief() }, &harness.ctx()).unwrap();

    let mut service = AutomationService::load(&harness.storage).unwrap();
    let first = started(&service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap()).0.clone();
    only_waits_for_the_cloud(&mut service, &first, &harness);
    harness.clock.advance_millis(LIMIT);
    service.follow(&BTreeSet::new(), &harness.ctx());
    started(&service.begin(&slot("auto_anywhere", START), &harness.ctx()).unwrap());
    let staged: Vec<_> =
        harness.engine.stages.lock().unwrap().iter().map(|request| request.workspace_directory.clone()).collect();
    assert_eq!(staged, [Some(project.clone()), None]);
    assert_eq!(harness.engine.projects(), [Some(project.clone()), None]);

    let kept: serde_json::Value = serde_json::from_slice(&harness.storage.get().unwrap()).unwrap();
    let named: Vec<_> = kept["tasks"].as_array().unwrap().iter().map(|task| task.get("workspaceDirectory")).collect();
    assert_eq!(named, [None, Some(&serde_json::json!("/work/project-b"))]);

    // The run goes on where it began, whatever project its task is given meanwhile.
    let moved = TaskEdit { project: Some(CanonicalDirectory::new("/work/project-c").unwrap()), ..TaskEdit::default() };
    service.update_task(&automation("auto_brief"), moved, &harness.ctx()).unwrap();
    let service = AutomationService::load(&harness.storage).unwrap();
    let at_work: Vec<_> = service.unattended().into_iter().map(|run| run.workspace_directory).collect();
    assert_eq!(at_work, [Some(project), None]);
}

#[test]
fn another_engine_hears_of_the_runs_that_go_on_and_steers_none_before_it_confirmed_them() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    // The switch is lost twice, so the run is staged when its engine ends.
    harness.engine.script_stage(StageScript::LoseReceiptAdmitted);
    harness.engine.unreachable_for(1);
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let staged = service.run(started(&outcome).0).unwrap().staged.clone();
    harness.engine.restart();

    let mut service = AutomationService::load(&harness.storage).unwrap();
    let recovered = service.recover_on_startup(&harness.ctx());
    assert_eq!((recovered[0].phase.clone(), harness.engine.unattended()), (RunPhase::Staged, vec![staged.clone()]));
    assert_eq!(harness.engine.execution_count(), 0, "a start only looks");

    harness.engine.restart();
    harness.engine.confirm_none_of_the_next(1);
    assert_eq!(service.follow(&BTreeSet::new(), &harness.ctx())[0].phase, RunPhase::Staged);
    assert_eq!(harness.engine.execution_count(), 0);
    let followed = service.follow(&BTreeSet::new(), &harness.ctx());
    assert!(matches!(followed[0].phase, RunPhase::Running { .. }), "{followed:?}");
    assert_eq!((harness.engine.stage_count(), harness.engine.execution_count()), (1, 1));

    // One whose turn already runs is only told of.
    harness.engine.restart();
    service.follow(&BTreeSet::new(), &harness.ctx());
    assert_eq!(harness.engine.unattended(), [staged]);
    assert_eq!((harness.engine.stage_count(), harness.engine.execution_count()), (1, 1));
}

#[test]
fn a_switch_lost_with_its_engine_is_only_repeated_on_one_that_confirmed_the_run() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    harness.engine.end_before_next_steer(0);
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    assert_eq!(harness.engine.execution_count(), 1, "the next engine knows the run before its turn starts");
    assert!(matches!(started(&outcome).1, RunPhase::Running { .. }), "{outcome:?}");

    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    harness.engine.end_before_next_steer(1);
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    assert_eq!((started(&outcome).1, harness.engine.execution_count()), (&RunPhase::Staged, 0));
    let followed = service.follow(&BTreeSet::new(), &harness.ctx());
    assert!(matches!(followed[0].phase, RunPhase::Running { .. }), "{followed:?}");
    assert_eq!((harness.engine.stage_count(), harness.engine.execution_count()), (1, 1));
}

/// The stored task asks to run as `agent`.
fn asks_to_run_as(harness: &Harness, agent: &str) -> AutomationService {
    let mut document: serde_json::Value = serde_json::from_slice(&harness.storage.get().unwrap()).unwrap();
    document["tasks"][0]["agent"] = agent.into();
    harness.storage.put(&serde_json::to_vec(&document).unwrap());
    AutomationService::load(&harness.storage).unwrap()
}

#[test]
fn a_task_that_asks_for_no_sandbox_is_refused_on_the_record_without_an_engine() {
    for agent in ["codepuppy-unsandboxed", "unsandboxed"] {
        let harness = Harness::at(START);
        service_with(&harness, brief());
        let mut service = asks_to_run_as(&harness, agent);
        harness.clock.advance_millis(HOUR);
        assert_eq!(service.due_at(&harness.clock, &harness.zone), DueWork::Passed, "no engine is started for it");
        service.tick(&harness.ctx()).unwrap();
        let refused = RunPhase::Failed { reason: RunFailureReason::UnsandboxedRefused };
        assert_eq!(service.snapshot().runs[0].phase, refused);
        assert_eq!(service.due_at(&harness.clock, &harness.zone), DueWork::Nothing, "the slot is used up");
        harness.clock.advance_millis(1);
        let by_hand = service.run_now(&automation("auto_brief"), &harness.ctx()).unwrap();
        assert_eq!(started(&by_hand).1, &refused);
        assert_eq!(harness.engine.calls(), (0, 0, 0, 0));

        // Neither a change of the task nor the switch makes it another request, and it is kept on disk.
        let edit = TaskEdit { name: Some(String::from("n")), prompt: Some(String::from("p")), ..TaskEdit::default() };
        service.update_task(&automation("auto_brief"), edit, &harness.ctx()).unwrap();
        service.set_enabled(&automation("auto_brief"), true, &harness.ctx()).unwrap();
        let reloaded = AutomationService::load(&harness.storage).unwrap();
        assert!(reloaded.refuses_to_run(&automation("auto_brief")));
        assert_eq!(reloaded.snapshot(), service.snapshot());

        let kept = crate::runner::MAX_HISTORY_PER_AUTOMATION;
        for _ in 0..kept + 5 {
            harness.clock.advance_millis(1);
            service.run_now(&automation("auto_brief"), &harness.ctx()).unwrap();
        }
        assert_eq!(service.history(&automation("auto_brief")).len(), kept);
    }
}

#[test]
fn a_task_stored_with_any_other_tier_runs() {
    for agent in ["codepuppy-readonly", "codepuppy-ask", "build"] {
        let harness = Harness::at(START);
        service_with(&harness, brief());
        let mut service = asks_to_run_as(&harness, agent);
        service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
        assert_eq!(harness.engine.execution_count(), 1, "{agent}");
    }
}

// ── changing and removing a task ────────────────────────────────────────────────────────────────

#[test]
fn a_changed_task_keeps_its_switch_and_runs_and_a_new_schedule_counts_from_now() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    let id = automation("auto_brief");
    let outcome = service.run_now(&id, &harness.ctx()).unwrap();
    harness.clock.advance_millis(HOUR / 2);

    // The same schedule stays where it was.
    let change = |schedule| Command::UpdateTask {
        id: automation("auto_brief"),
        edit: TaskEdit {
            name: Some(String::from("晨报")),
            prompt: Some(String::from("写一份晨报")),
            schedule: Some(schedule),
            ..TaskEdit::default()
        },
    };
    service.apply(change(ScheduleSpec::Interval { every_minutes: 60 }), &harness.ctx()).unwrap();
    let task = service.task(&id).unwrap().clone();
    assert_eq!((task.name.as_str(), task.prompt.as_str()), ("晨报", "写一份晨报"));
    assert_eq!((task.next_due, task.anchor), (Some(at(START + i64::from(HOUR))), at(START)));
    assert!(service.run(started(&outcome).0).is_some_and(|run| !run.phase.is_terminal()), "its run goes on");

    // A run that has yet to begin keeps its place, and is told what the task says then.
    harness.clock.advance_millis(HOUR / 2);
    let waits = started(&service.tick(&harness.ctx()).unwrap().started[0]).0.clone();
    service.apply(change(ScheduleSpec::Interval { every_minutes: 30 }), &harness.ctx()).unwrap();
    let now = START + i64::from(HOUR);
    let task = service.task(&id).unwrap().clone();
    assert_eq!((&service.run(&waits).unwrap().phase, task.anchor), (&RunPhase::Queued, at(now)));
    assert_eq!(task.next_due, Some(at(now + i64::from(HOUR / 2))));

    // One that is off stays off, and what is stored is what is shown.
    service.set_enabled(&id, false, &harness.ctx()).unwrap();
    service.apply(change(ScheduleSpec::Interval { every_minutes: 60 }), &harness.ctx()).unwrap();
    let task = service.task(&id).unwrap();
    assert_eq!((task.enabled, task.next_due), (false, None));
    assert_eq!(AutomationService::load(&harness.storage).unwrap().snapshot(), service.snapshot());
}

#[test]
fn a_change_of_one_thing_leaves_the_others_and_is_there_after_a_restart() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    let id = automation("auto_brief");
    let project = CanonicalDirectory::new("/work/project-b").unwrap();
    let model = EngineModelRef {
        provider_id: ProviderId::new("codepuppy").unwrap(),
        model_id: ModelId::new("deepseek-v4-pro").unwrap(),
    };
    let made = TaskOptions { model: Some(model.clone()), ..TaskOptions::default() };
    service.upsert_task_in(brief(), None, made, &harness.ctx()).unwrap();
    let options = TaskOptions { notify: false, max_minutes: 60, model: Some(model.clone()) };
    let ctx = harness.ctx();
    let mut change = |edit| service.update_task(&id, edit, &ctx).unwrap();
    change(TaskEdit { notify: Some(false), ..TaskEdit::default() });
    change(TaskEdit { max_minutes: Some(60), ..TaskEdit::default() });
    change(TaskEdit { project: Some(project.clone()), ..TaskEdit::default() });
    change(TaskEdit { name: Some(String::from("晨报")), ..TaskEdit::default() });
    change(TaskEdit { prompt: Some(String::from("写一份晨报")), ..TaskEdit::default() });
    // One that is recorded again is handled as before.
    service.upsert_task(service.task(&id).unwrap().clone(), &harness.ctx()).unwrap();
    let mut service = AutomationService::load(&harness.storage).unwrap();
    let task = service.task(&id).unwrap();
    assert_eq!((task.name.as_str(), task.prompt.as_str()), ("晨报", "写一份晨报"));
    assert_eq!((&task.schedule, task.next_due), (&brief().schedule, Some(at(START + i64::from(HOUR)))));
    assert_eq!((service.options(&id), service.workspace_directory(&id)), (options, Some(&project)));
    service.run_now(&id, &harness.ctx()).unwrap();
    assert_eq!(harness.engine.stages.lock().unwrap().last().unwrap().model, Some(model));
}

// ── the end of a run ────────────────────────────────────────────────────────────────────────────

#[test]
fn whoever_tells_the_user_hears_once_of_every_run_that_ended_by_itself() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    let id = automation("auto_brief");
    let quiet = TaskEdit { notify: Some(false), ..TaskEdit::default() };
    let run = |service: &mut AutomationService, outcome: TurnOutcome| {
        harness.clock.advance_millis(1);
        let begun = service.run_now(&id, &harness.ctx()).unwrap();
        assert_eq!(service.take_ended(), [], "it has only begun");
        harness.engine.finish(&service.run(started(&begun).0).unwrap().staged.clone(), outcome);
        service.follow(&BTreeSet::new(), &harness.ctx());
        started(&begun).0.clone()
    };
    *harness.engine.answer.lock().unwrap() = Some(format!("\n  三处改动 {}\n第二行", "长".repeat(200)));
    let run_id = run(&mut service, TurnOutcome::Completed { report: report() });
    let summary = service.run(&run_id).unwrap().summary.clone().unwrap();
    assert!(summary.starts_with("三处改动 长") && summary.chars().count() == 120, "{summary}");
    let told = service.take_ended();
    assert_eq!(told.len(), 1);
    assert_eq!((told[0].name.as_str(), told[0].notify), ("每小时整理", true));
    assert_eq!(&told[0].run, service.run(&run_id).unwrap());
    service.follow(&BTreeSet::new(), &harness.ctx());
    assert_eq!(service.take_ended(), [], "nobody hears of it twice");
    let kept = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(kept.run(&run_id).unwrap().summary, Some(summary));

    service.update_task(&id, quiet, &harness.ctx()).unwrap();
    let failed = run(&mut service, TurnOutcome::Failed);
    assert_eq!(service.run(&failed).unwrap().summary, None);
    assert!(matches!(&service.take_ended()[..], [ended] if !ended.notify && ended.run.run_id == failed));

    // The user knows of what they stopped.
    harness.clock.advance_millis(1);
    let begun = service.run_now(&id, &harness.ctx()).unwrap();
    stopped(&mut service, started(&begun).0, &harness);
    assert_eq!(service.take_ended(), []);

    // One that ended while nobody was here is told of after the next start; a refused one at once.
    harness.clock.advance_millis(1);
    let begun = service.run_now(&id, &harness.ctx()).unwrap();
    harness.engine.finish(&service.run(started(&begun).0).unwrap().staged.clone(), TurnOutcome::Failed);
    let mut service = AutomationService::load(&harness.storage).unwrap();
    service.recover_on_startup(&harness.ctx());
    assert_eq!(service.take_ended().len(), 1);
    let mut service = asks_to_run_as(&harness, "unsandboxed");
    harness.clock.advance_millis(1);
    service.run_now(&id, &harness.ctx()).unwrap();
    assert_eq!(service.take_ended().len(), 1);
}

#[test]
fn a_turn_at_work_for_as_long_as_its_task_allows_is_stopped_and_one_that_only_waits_is_not() {
    const MINUTE: u32 = 60_000;
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    let id = automation("auto_brief");
    let none = BTreeSet::new();
    let begun = service.run_now(&id, &harness.ctx()).unwrap();
    let run_id = started(&begun).0.clone();
    service.follow(&none, &harness.ctx());
    harness.clock.advance_millis(15 * MINUTE - 1);
    service.follow(&none, &harness.ctx());
    assert!(!service.run(&run_id).unwrap().phase.is_terminal());
    harness.clock.advance_millis(1);
    // An engine that does not answer is asked again.
    harness.engine.unreachable_for(1);
    assert!(!service.follow(&none, &harness.ctx())[0].phase.is_terminal());
    service.follow(&none, &harness.ctx());
    harness.clock.advance_millis(15 * MINUTE);
    let followed = service.follow(&none, &harness.ctx());
    let too_long = RunPhase::Failed { reason: RunFailureReason::TooLong };
    assert_eq!(followed[0].phase, too_long);
    assert_eq!(AutomationService::load(&harness.storage).unwrap().run(&run_id).unwrap().phase, too_long);
    assert_eq!(service.take_ended().len(), 1, "the user hears of it once");

    // The task may give its runs more time, and what the cloud goes on with is not the turn's.
    let longer = TaskEdit { max_minutes: Some(120), ..TaskEdit::default() };
    service.update_task(&id, longer, &harness.ctx()).unwrap();
    let begun = service.run_now(&id, &harness.ctx()).unwrap();
    let run_id = started(&begun).0.clone();
    let staged = service.run(&run_id).unwrap().staged.clone();
    service.record_cloud_job(&staged.session_id, reported("job_1", CloudJobState::Running), &harness.ctx()).unwrap();
    service.follow(&none, &harness.ctx());
    harness.clock.advance_millis(119 * MINUTE);
    service.follow(&none, &harness.ctx());
    assert!(!service.run(&run_id).unwrap().phase.is_terminal());
    harness.engine.finish(&staged, TurnOutcome::Completed { report: report() });
    service.follow(&none, &harness.ctx());
    harness.clock.advance_millis(300 * MINUTE);
    service.follow(&none, &harness.ctx());
    assert!(!service.run(&run_id).unwrap().phase.is_terminal(), "its cloud job goes on");
}

#[test]
fn a_change_that_is_no_task_or_cannot_be_written_leaves_it_as_it_was() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    let before = service.snapshot().tasks;
    let edit = |name: &str, prompt: &str, every_minutes| TaskEdit {
        name: Some(name.to_owned()),
        prompt: Some(prompt.to_owned()),
        schedule: Some(ScheduleSpec::Interval { every_minutes }),
        ..TaskEdit::default()
    };
    let id = automation("auto_brief");
    for (id, edit, refused) in [
        (&id, edit(" ", "p", 60), DomainError::BlankTask),
        (&id, edit("n", "\n", 60), DomainError::BlankTask),
        (&id, edit("n", "p", 0), DomainError::InvalidSchedule),
        (&automation("auto_gone"), edit("n", "p", 60), DomainError::UnknownAutomation),
    ] {
        assert_eq!(service.update_task(id, edit, &harness.ctx()), Err(refused));
    }
    let denied = || MutationFailure::definite(StorageFailure::PermissionDenied);
    harness.storage.fail_next_write(denied());
    assert!(service.update_task(&id, edit("n", "p", 30), &harness.ctx()).is_err());
    harness.storage.fail_next_write(denied());
    assert!(service.delete_task(&id, &harness.ctx()).is_err());
    harness.storage.fail_next_write(denied());
    assert!(service.set_enabled(&id, false, &harness.ctx()).is_err());
    harness.storage.fail_next_write(denied());
    let another = AutomationTask { id: automation("auto_another"), ..brief() };
    assert!(service.upsert_task(another, &harness.ctx()).is_err());
    assert_eq!(service.snapshot().tasks, before);
}

#[test]
fn a_removed_task_is_gone_from_disk_and_its_run_is_stopped_once_and_let_go() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    let id = automation("auto_brief");
    let ended = service.begin(&slot("auto_brief", START - 1), &harness.ctx()).unwrap();
    stopped(&mut service, started(&ended).0, &harness);
    let outcome = service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    let run_id = started(&outcome).0.clone();

    service.apply(Command::DeleteTask { id: id.clone() }, &harness.ctx()).unwrap();
    let mut service = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(service.snapshot().tasks, []);
    assert_eq!(service.history(&id).len(), 1, "only the run that has not ended is still looked after");
    assert_eq!(service.delete_task(&id, &harness.ctx()), Err(DomainError::UnknownAutomation));

    // An engine that does not answer keeps the run for the next look.
    harness.engine.unreachable_for(2);
    service.follow(&BTreeSet::new(), &harness.ctx());
    service.forget_deleted(&harness.ctx());
    assert!(service.has_unfinished());
    service.follow(&BTreeSet::new(), &harness.ctx());
    assert_eq!(service.run(&run_id).unwrap().phase, RunPhase::Cancelled);
    assert_eq!(harness.engine.unattended(), []);
    service.forget_deleted(&harness.ctx());
    assert_eq!(AutomationService::load(&harness.storage).unwrap().snapshot().runs, []);

    harness.clock.advance_millis(HOUR);
    assert_eq!(service.due_at(&harness.clock, &harness.zone), DueWork::Nothing);
    assert_eq!((harness.engine.stage_count(), harness.engine.execution_count()), (2, 2));
}

#[test]
fn the_staged_run_of_a_removed_task_never_starts_its_turn() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, brief());
    harness.engine.script_stage(StageScript::LoseReceiptAdmitted);
    harness.engine.unreachable_for(1);
    service.begin(&slot("auto_brief", START), &harness.ctx()).unwrap();
    service.delete_task(&automation("auto_brief"), &harness.ctx()).unwrap();
    service.follow(&BTreeSet::new(), &harness.ctx());
    assert_eq!(service.snapshot().runs[0].phase, RunPhase::Cancelled);
    assert_eq!(harness.engine.execution_count(), 0);
}

fn at_nine(id: &str) -> AutomationTask {
    AutomationTask { schedule: ScheduleSpec::cron("0 9 * * *").unwrap(), ..hourly(id, CatchUpPolicy::default()) }
}

#[test]
fn while_all_are_paused_none_is_due_and_what_passed_is_not_made_up_for() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::RunOnceOnWake));
    service.apply(Command::SetPaused { paused: true }, &harness.ctx()).unwrap();
    assert!(service.paused() && service.snapshot().paused);
    // Neither a task that is switched on, made or changed meanwhile comes due.
    let id = automation("auto_brief");
    service.set_enabled(&id, false, &harness.ctx()).unwrap();
    service.set_enabled(&id, true, &harness.ctx()).unwrap();
    service.upsert_task(at_nine("auto_nine"), &harness.ctx()).unwrap();
    let edit = TaskEdit { schedule: Some(ScheduleSpec::cron("5 * * * *").unwrap()), ..TaskEdit::default() };
    service.update_task(&automation("auto_nine"), edit, &harness.ctx()).unwrap();
    harness.clock.advance_millis(48 * 3_600_000);
    assert_eq!(service.due_at(&harness.clock, &harness.zone), DueWork::Nothing);
    assert_eq!(service.tick(&harness.ctx()).unwrap(), TickReport::default());
    // The user still starts one.
    assert!(matches!(service.run_now(&id, &harness.ctx()), Ok(BeginOutcome::Started { .. })));
    // It is paused after a restart as well.
    let mut service = AutomationService::load(&harness.storage).unwrap();
    assert!(service.paused());

    service.set_paused(false, &harness.ctx()).unwrap();
    let now = harness.clock.now_utc();
    assert!(!service.paused());
    assert!(service.snapshot().tasks.iter().all(|task| task.next_due.is_some_and(|due| due > now)), "from now on");
    assert_eq!(service.due_at(&harness.clock, &harness.zone), DueWork::Nothing);
}

#[test]
fn a_pause_that_cannot_be_written_changes_nothing() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, at_nine("auto_nine"));
    let before = service.snapshot();
    harness.storage.fail_next_write(MutationFailure::Definite { error: StorageFailure::StorageFull });
    assert_eq!(service.set_paused(true, &harness.ctx()), Err(DomainError::Storage(StorageFailure::StorageFull)));
    assert_eq!(service.snapshot().tasks, before.tasks);
    assert!(!service.paused());
}

#[test]
fn in_another_time_zone_nine_is_nine_there_and_what_is_due_stays_due() {
    let mut harness = Harness::at(START);
    let mut service = service_with(&harness, at_nine("auto_nine"));
    service.upsert_task(hourly("auto_hourly", CatchUpPolicy::default()), &harness.ctx()).unwrap();
    let due = |service: &AutomationService, id: &str| service.task(&automation(id)).unwrap().next_due.unwrap();
    let wall = |harness: &Harness, at| (harness.zone.local(at).hour, harness.zone.local(at).minute);
    let (nine, hour) = (due(&service, "auto_nine"), due(&service, "auto_hourly"));
    assert_eq!(wall(&harness, nine), (9, 0));

    harness.zone = LocalZone::fixed(-300);
    service.moved_to_zone(&harness.ctx());
    let there = due(&service, "auto_nine");
    assert_ne!(there, nine);
    assert_eq!(wall(&harness, there), (9, 0));
    assert_eq!(due(&service, "auto_hourly"), hour, "an interval has no wall");
    let stored = AutomationService::load(&harness.storage).unwrap();
    assert_eq!(due(&stored, "auto_nine"), there);

    let late = there.epoch_millis() + 60_000 - harness.clock.now_utc().epoch_millis();
    harness.clock.advance_millis(u32::try_from(late).unwrap());
    harness.zone = LocalZone::fixed(480);
    service.moved_to_zone(&harness.ctx());
    assert_eq!(due(&service, "auto_nine"), there, "it is due already");
}

#[test]
fn i46_waiting_run_is_frozen_across_account_switch_and_resumes_only_for_original_account() {
    use codepuppy_contracts::entities::AccountId;

    let acct_a = AccountId::new("acct_a").unwrap();
    let acct_b = AccountId::new("acct_b").unwrap();

    let harness = Harness::at(START);
    harness.engine.set_account(Some(acct_a.clone()));
    let mut service = service_with(&harness, hourly("auto_one", CatchUpPolicy::SkipMissed));
    service.upsert_task(hourly("auto_two", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();
    service.upsert_task(hourly("auto_three", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();

    // Account A occupies the single slot with auto_one, then claims auto_two -> Queued.
    let active = service.run_now(&automation("auto_one"), &harness.ctx()).unwrap();
    let active_id = started(&active).0.clone();
    let active_staged = service.run(&active_id).unwrap().staged.clone();
    let queued = service.run_now(&automation("auto_two"), &harness.ctx()).unwrap();
    let (queued_id, queued_phase) = (started(&queued).0.clone(), started(&queued).1.clone());
    assert_eq!(queued_phase, RunPhase::Queued);
    assert_eq!((harness.engine.stage_count(), harness.engine.execution_count()), (1, 1));

    // Account A's active run finishes, engine is momentarily taking permissions back so auto_three waits for engine.
    harness.engine.finish(&active_staged, TurnOutcome::Completed { report: report() });
    service.follow(&BTreeSet::new(), &harness.ctx());
    harness.engine.has_taken_back.store(true, Ordering::SeqCst);
    harness.clock.advance_millis(1_000);
    let waiting_engine = service.run_now(&automation("auto_three"), &harness.ctx()).unwrap();
    let waiting_engine_id = started(&waiting_engine).0.clone();
    assert!(matches!(started(&waiting_engine).1, RunPhase::Queued | RunPhase::WaitsForEngine));

    // Switch to Account B and restart engine (slot is free and engine takes runs).
    harness.engine.set_account(Some(acct_b.clone()));
    harness.engine.restart();

    // Double wake under Account B MUST NOT start Account A's queued or engine-waiting runs!
    service.tick(&harness.ctx()).unwrap();
    service.tick(&harness.ctx()).unwrap();
    assert_eq!(
        (harness.engine.stage_count(), harness.engine.execution_count()),
        (1, 1),
        "Account B must never execute waiting runs claimed by Account A"
    );
    assert_eq!(service.run(&queued_id).unwrap().phase, RunPhase::Queued, "original run_id stays frozen");
    assert!(service.run(&waiting_engine_id).unwrap().phase.is_waiting(), "engine-waiting run stays frozen");

    // Stopping a waiting run is never refused based on account: B can stop waiting_engine_id,
    // while un-stopped queued_id remains frozen until Account A returns.
    assert_eq!(service.stop(&waiting_engine_id, &harness.ctx()), Ok(RunPhase::Cancelled));
    assert_eq!(service.run(&queued_id).unwrap().phase, RunPhase::Queued);

    // Account A signs back in -> A's un-stopped waiting run resumes with its original run_id and executes once!
    harness.engine.set_account(Some(acct_a));
    service.tick(&harness.ctx()).unwrap();
    assert_eq!((harness.engine.stage_count(), harness.engine.execution_count()), (2, 2));
    assert!(matches!(service.run(&queued_id).unwrap().phase, RunPhase::Running { .. }));
}

#[test]
fn clock_setback_realigns_due_cursor_on_tick_and_startup_recovery() {
    // 2026-12-27 10:00 UTC+8 (2026-12-27 02:00 UTC).
    const DAY_MS: i64 = 24 * 3_600_000;
    const DEC25_0900_CST_UTC: i64 = 1_798_160_400_000;
    const DEC25_1000_CST_UTC: i64 = DEC25_0900_CST_UTC + 3_600_000;
    const DEC26_0900_CST_UTC: i64 = DEC25_0900_CST_UTC + DAY_MS;
    const DEC27_1000_CST_UTC: i64 = DEC25_1000_CST_UTC + 2 * DAY_MS;
    const DEC28_0900_CST_UTC: i64 = DEC25_0900_CST_UTC + 3 * DAY_MS;

    let harness = Harness::at(DEC27_1000_CST_UTC);
    let mut service = service_with(&harness, at_nine("auto_daily"));
    assert_eq!(service.task(&automation("auto_daily")).unwrap().next_due, Some(at(DEC28_0900_CST_UTC)));

    // Set system wall clock back 2 days to 2026-12-25 10:00 UTC+8.
    harness.clock.shift_wall_millis(-2 * DAY_MS);

    // Path 1: Reload from disk and recover on startup must realign next_due to Dec 26 09:00.
    let mut recovered = AutomationService::load(&harness.storage).unwrap();
    recovered.recover_on_startup(&harness.ctx());
    assert_eq!(recovered.task(&automation("auto_daily")).unwrap().next_due, Some(at(DEC26_0900_CST_UTC)));

    // Path 2: Already running service detects stale future next_due via due_at_for and realigns on tick.
    assert_eq!(service.due_at_for(&harness.clock, &harness.zone, None), DueWork::Passed);
    service.tick(&harness.ctx()).unwrap();
    assert_eq!(service.task(&automation("auto_daily")).unwrap().next_due, Some(at(DEC26_0900_CST_UTC)));
    assert_eq!(
        AutomationService::load(&harness.storage).unwrap().task(&automation("auto_daily")).unwrap().next_due,
        Some(at(DEC26_0900_CST_UTC))
    );

    // Advancing to Dec 26 09:00 runs the plan on time.
    harness.clock.advance_millis(23 * HOUR);
    assert_eq!(service.due_at_for(&harness.clock, &harness.zone, None), DueWork::Start);
    service.tick(&harness.ctx()).unwrap();
    assert_eq!(harness.engine.execution_count(), 1);
}

#[test]
fn clock_setback_does_not_extend_cloud_wait_slot_reservation() {
    const MINUTE: u32 = 60_000;
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_first", CatchUpPolicy::SkipMissed));
    service.upsert_task(hourly("auto_second", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();

    // First task starts (default 15 min limit), spawns a cloud job, and finishes its turn at +5 min.
    let begun = service.run_now(&automation("auto_first"), &harness.ctx()).unwrap();
    let first_id = started(&begun).0.clone();
    let first_staged = service.run(&first_id).unwrap().staged.clone();
    service
        .record_cloud_job(&first_staged.session_id, reported("job_wait", CloudJobState::Running), &harness.ctx())
        .unwrap();
    harness.clock.advance_millis(5 * MINUTE);
    harness.engine.finish(&first_staged, TurnOutcome::Completed { report: report() });
    service.follow(&BTreeSet::new(), &harness.ctx());

    // Wall clock is set back 2 hours while monotonic time keeps advancing.
    harness.clock.shift_wall_millis(-2 * i64::from(HOUR));

    // Queue second task now: only 5 min elapsed (< 15 min limit), so it still waits.
    let queued = service.run_now(&automation("auto_second"), &harness.ctx()).unwrap();
    assert_eq!(started(&queued).1, &RunPhase::Queued);

    // 10 more real minutes pass (15 min total monotonic elapsed >= 15 min limit), even though wall clock
    // is still 1h45m behind started_at: the cloud wait must release the slot and start auto_second.
    harness.clock.advance_millis(10 * MINUTE);
    assert_eq!(service.due_at_for(&harness.clock, &harness.zone, None), DueWork::Start);
    service.tick(&harness.ctx()).unwrap();
    assert_eq!(harness.engine.execution_count(), 2);
}

#[test]
fn clock_setback_releases_old_slots_beyond_five_minutes_and_keeps_small_corrections() {
    const DAY_MS: i64 = 24 * 3_600_000;
    const DEC26_0900_CST_UTC: i64 = 1_798_160_400_000 + DAY_MS;
    const DEC27_0900_CST_UTC: i64 = DEC26_0900_CST_UTC + DAY_MS;
    const DEC28_0900_CST_UTC: i64 = DEC27_0900_CST_UTC + DAY_MS;

    // 1. Daily plan ran at Dec 27 09:00, then wall clock is set back 1 day to Dec 26 08:50:
    //    Dec 26 09:00 runs once, and Dec 27 09:00 ALSO runs once with a distinct run_id (old record stays).
    {
        let harness = Harness::at(DEC27_0900_CST_UTC - 60_000);
        let mut service = service_with(&harness, at_nine("auto_daily"));
        harness.clock.advance_millis(60_000);
        let first_tick = service.tick(&harness.ctx()).unwrap();
        let (first_id, _) = started(&first_tick.started[0]);
        let first_id = first_id.clone();
        let first_staged = service.run(&first_id).unwrap().staged.clone();
        harness.engine.finish(&first_staged, TurnOutcome::Completed { report: report() });
        service.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!(harness.engine.execution_count(), 1);

        // Set back 1 day + 10 min -> Dec 26 08:50 UTC+8.
        harness.clock.shift_wall_millis(-(DAY_MS + 10 * 60_000));
        assert_eq!(service.due_at_for(&harness.clock, &harness.zone, None), DueWork::Passed);
        service.tick(&harness.ctx()).unwrap();
        assert_eq!(service.task(&automation("auto_daily")).unwrap().next_due, Some(at(DEC26_0900_CST_UTC)));

        // Dec 26 09:00 runs once.
        harness.clock.advance_millis(10 * 60_000);
        assert_eq!(service.due_at_for(&harness.clock, &harness.zone, None), DueWork::Start);
        let dec26_tick = service.tick(&harness.ctx()).unwrap();
        let dec26_id = started(&dec26_tick.started[0]).0.clone();
        harness
            .engine
            .finish(&service.run(&dec26_id).unwrap().staged.clone(), TurnOutcome::Completed { report: report() });
        service.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!(harness.engine.execution_count(), 2);

        // Dec 27 09:00 comes around again -> must run ONCE with a new run_id, keeping first_id in history!
        harness.clock.advance_millis(24 * HOUR);
        assert_eq!(service.due_at_for(&harness.clock, &harness.zone, None), DueWork::Start);
        let dec27_tick = service.tick(&harness.ctx()).unwrap();
        let (dec27_id, _) = started(&dec27_tick.started[0]);
        assert_ne!(dec27_id, &first_id, "second run of released slot gets its own identity");
        assert!(service.run(&first_id).is_some(), "original run record stays in history");
        assert_eq!(harness.engine.execution_count(), 3);
    }

    // 2. Small correction (<= 5 min, here 5 seconds): slot already ran and does NOT run twice,
    //    and due_at_for must NOT report DueWork::Start for a slot that will be refused.
    {
        let harness = Harness::at(DEC28_0900_CST_UTC - 60_000);
        let mut service = service_with(&harness, at_nine("auto_small"));
        harness.clock.advance_millis(60_000);
        let first_tick = service.tick(&harness.ctx()).unwrap();
        let first_id = started(&first_tick.started[0]).0.clone();
        harness
            .engine
            .finish(&service.run(&first_id).unwrap().staged.clone(), TurnOutcome::Completed { report: report() });
        service.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!(harness.engine.execution_count(), 1);

        // Set clock back 5 seconds to 08:59:55 -> realigns next_due to 09:00, then advance 5s to 09:00.
        harness.clock.shift_wall_millis(-5_000);
        service.tick(&harness.ctx()).unwrap();
        harness.clock.advance_millis(5_000);
        assert_ne!(
            service.due_at_for(&harness.clock, &harness.zone, None),
            DueWork::Start,
            "no engine may be started for a slot that will be refused as Duplicate"
        );
        let second_tick = service.tick(&harness.ctx()).unwrap();
        assert!(
            second_tick.started.iter().all(|outcome| matches!(outcome, BeginOutcome::Duplicate { .. })),
            "5-second correction must not run the slot twice: {second_tick:?}"
        );
        assert_eq!(harness.engine.execution_count(), 1);
    }

    // 3. Hourly interval plan: created at 10:00, ran at 11:00, 12:00, 13:00; at 13:05 set back 2 hours
    //    to 11:05 -> 12:00 and 13:00 each run once again with distinct run_ids, old records stay.
    {
        let harness = Harness::at(START); // 10:00
        let mut service = service_with(&harness, hourly("auto_interval", CatchUpPolicy::SkipMissed));
        let mut old_ids = Vec::new();
        for _ in 0..3 {
            harness.clock.advance_millis(HOUR);
            let tick = service.tick(&harness.ctx()).unwrap();
            let id = started(&tick.started[0]).0.clone();
            harness
                .engine
                .finish(&service.run(&id).unwrap().staged.clone(), TurnOutcome::Completed { report: report() });
            service.follow(&BTreeSet::new(), &harness.ctx());
            old_ids.push(id);
        }
        assert_eq!(harness.engine.execution_count(), 3);

        // 13:05, then back 2 hours to 11:05.
        harness.clock.advance_millis(5 * 60_000);
        harness.clock.shift_wall_millis(-2 * i64::from(HOUR));
        assert_eq!(service.due_at_for(&harness.clock, &harness.zone, None), DueWork::Passed);
        service.tick(&harness.ctx()).unwrap();

        // 12:00 runs again once with new identity.
        harness.clock.advance_millis(55 * 60_000);
        assert_eq!(service.due_at_for(&harness.clock, &harness.zone, None), DueWork::Start);
        let tick_12 = service.tick(&harness.ctx()).unwrap();
        let id_12 = started(&tick_12.started[0]).0.clone();
        assert_ne!(id_12, old_ids[1]);
        harness
            .engine
            .finish(&service.run(&id_12).unwrap().staged.clone(), TurnOutcome::Completed { report: report() });
        service.follow(&BTreeSet::new(), &harness.ctx());

        // 13:00 runs again once with new identity.
        harness.clock.advance_millis(HOUR);
        assert_eq!(service.due_at_for(&harness.clock, &harness.zone, None), DueWork::Start);
        let tick_13 = service.tick(&harness.ctx()).unwrap();
        let id_13 = started(&tick_13.started[0]).0.clone();
        assert_ne!(id_13, old_ids[2]);
        assert_eq!(harness.engine.execution_count(), 5);
        for old in &old_ids {
            assert!(service.run(old).is_some(), "old run {old:?} must stay in history");
        }
    }
}

#[test]
fn run_without_resolved_model_is_never_handed_to_engine() {
    let harness = Harness::at(START);
    harness.engine.set_default_model(None);
    let mut service = service_with(&harness, hourly("auto_no_model", CatchUpPolicy::SkipMissed));

    let outcome = service.run_now(&automation("auto_no_model"), &harness.ctx()).unwrap();
    let (run_id, phase) = started(&outcome);
    assert_eq!(
        *phase,
        RunPhase::Failed { reason: RunFailureReason::EngineRefused },
        "a run without any resolved model must fail without handing off to the engine"
    );
    assert_eq!(harness.engine.stage_count(), 0, "no prompt may be staged without a resolved model");
    assert_eq!(harness.engine.execution_count(), 0);
    assert_eq!(service.run(run_id).unwrap().phase, RunPhase::Failed { reason: RunFailureReason::EngineRefused });
}

#[test]
fn pause_disable_and_delete_stop_waiting_runs_of_any_account_and_start_waiting_checks_paused_and_enabled() {
    use codepuppy_contracts::entities::AccountId;

    let acct_a = AccountId::new("acct_a").unwrap();

    // 1. A has one run at work and one waiting, signs out, everything is paused, A signs in -> nothing starts.
    {
        let harness = Harness::at(START);
        harness.engine.set_account(Some(acct_a.clone()));
        let mut service = service_with(&harness, hourly("auto_one", CatchUpPolicy::SkipMissed));
        service.upsert_task(hourly("auto_two", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();

        let active = service.run_now(&automation("auto_one"), &harness.ctx()).unwrap();
        let active_id = started(&active).0.clone();
        let active_staged = service.run(&active_id).unwrap().staged.clone();
        let waiting = service.run_now(&automation("auto_two"), &harness.ctx()).unwrap();
        let waiting_id = started(&waiting).0.clone();
        assert_eq!(service.run(&waiting_id).unwrap().phase, RunPhase::Queued);

        // A signs out, everything is paused.
        harness.engine.set_account(None);
        service.set_paused(true, &harness.ctx()).unwrap();
        assert_eq!(
            service.run(&waiting_id).unwrap().phase,
            RunPhase::Cancelled,
            "pausing must cancel waiting runs regardless of account"
        );
        // Stored on disk immediately.
        assert_eq!(
            AutomationService::load(&harness.storage).unwrap().run(&waiting_id).unwrap().phase,
            RunPhase::Cancelled
        );

        // Active run finishes, A signs back in -> nothing starts.
        harness.engine.finish(&active_staged, TurnOutcome::Completed { report: report() });
        harness.engine.set_account(Some(acct_a.clone()));
        service.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!(service.due_at_for(&harness.clock, &harness.zone, Some(&acct_a)), DueWork::Nothing);
        service.tick(&harness.ctx()).unwrap();
        assert_eq!((harness.engine.stage_count(), harness.engine.execution_count()), (1, 1));
    }

    // 2. Switching off or deleting an automation while signed out cancels/removes A's waiting run.
    {
        let harness = Harness::at(START);
        harness.engine.set_account(Some(acct_a.clone()));
        let mut service = service_with(&harness, hourly("auto_one", CatchUpPolicy::SkipMissed));
        service.upsert_task(hourly("auto_off", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();
        service.upsert_task(hourly("auto_del", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();

        let active_id = started(&service.run_now(&automation("auto_one"), &harness.ctx()).unwrap()).0.clone();
        let active_staged = service.run(&active_id).unwrap().staged.clone();
        let off_id = started(&service.run_now(&automation("auto_off"), &harness.ctx()).unwrap()).0.clone();
        let del_id = started(&service.run_now(&automation("auto_del"), &harness.ctx()).unwrap()).0.clone();

        harness.engine.set_account(None);
        service.set_enabled(&automation("auto_off"), false, &harness.ctx()).unwrap();
        service.delete_task(&automation("auto_del"), &harness.ctx()).unwrap();
        assert_eq!(service.run(&off_id).unwrap().phase, RunPhase::Cancelled);
        assert!(service.run(&del_id).is_none());

        harness.engine.finish(&active_staged, TurnOutcome::Completed { report: report() });
        harness.engine.set_account(Some(acct_a.clone()));
        service.follow(&BTreeSet::new(), &harness.ctx());
        service.tick(&harness.ctx()).unwrap();
        assert_eq!((harness.engine.stage_count(), harness.engine.execution_count()), (1, 1));
    }

    // 3. Defense-in-depth: even if a ledger on disk has a scheduled Queued run while paused or disabled,
    //    due_at_for and start_waiting re-check paused and enabled and refuse to start it.
    {
        let harness = Harness::at(START);
        harness.engine.set_account(Some(acct_a.clone()));
        let mut service = service_with(&harness, hourly("auto_one", CatchUpPolicy::SkipMissed));
        service.upsert_task(hourly("auto_two", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();
        let active_id = started(&service.run_now(&automation("auto_one"), &harness.ctx()).unwrap()).0.clone();
        let active_staged = service.run(&active_id).unwrap().staged.clone();
        let queued_id = started(&service.begin(&slot("auto_two", START), &harness.ctx()).unwrap()).0.clone();
        harness.engine.finish(&active_staged, TurnOutcome::Completed { report: report() });
        service.follow(&BTreeSet::new(), &harness.ctx());

        // Simulate a paused ledger containing an uncancelled Queued run on disk.
        let mut doc: serde_json::Value = serde_json::from_slice(&harness.storage.get().unwrap()).unwrap();
        doc["paused"] = serde_json::json!(true);
        harness.storage.put(&serde_json::to_vec(&doc).unwrap());
        let mut reloaded = AutomationService::load(&harness.storage).unwrap();
        assert_ne!(reloaded.due_at_for(&harness.clock, &harness.zone, Some(&acct_a)), DueWork::Start);
        reloaded.tick(&harness.ctx()).unwrap();
        assert_eq!(reloaded.run(&queued_id).unwrap().phase, RunPhase::Queued);
        assert_eq!(harness.engine.execution_count(), 1);

        // Unpause, disable auto_two on disk -> still must not start.
        doc["paused"] = serde_json::json!(false);
        doc["tasks"][1]["enabled"] = serde_json::json!(false);
        harness.storage.put(&serde_json::to_vec(&doc).unwrap());
        let mut reloaded = AutomationService::load(&harness.storage).unwrap();
        assert_ne!(reloaded.due_at_for(&harness.clock, &harness.zone, Some(&acct_a)), DueWork::Start);
        reloaded.tick(&harness.ctx()).unwrap();
        assert_eq!(reloaded.run(&queued_id).unwrap().phase, RunPhase::Queued);
        assert_eq!(harness.engine.execution_count(), 1);
    }
}

#[test]
fn sent_run_is_followed_timed_out_stopped_and_reported_across_sign_in_changes() {
    use codepuppy_contracts::entities::AccountId;

    let acct_a = AccountId::new("acct_a").unwrap();
    let acct_b = AccountId::new("acct_b").unwrap();

    // Case 1: Started by A, then A signs out -> followed to end, timed out, stopped, run_now tells truth.
    {
        let harness = Harness::at(START);
        harness.engine.set_account(Some(acct_a.clone()));
        let mut service = service_with(&harness, hourly("auto_one", CatchUpPolicy::SkipMissed));
        service.upsert_task(hourly("auto_two", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();

        // 1a. Followed to completion after sign-out.
        let run1_id = started(&service.run_now(&automation("auto_one"), &harness.ctx()).unwrap()).0.clone();
        let run1_staged = service.run(&run1_id).unwrap().staged.clone();
        harness.engine.set_account(None);
        assert_eq!(service.run_now(&automation("auto_one"), &harness.ctx()), Err(DomainError::AlreadyRunning));
        harness.engine.finish(&run1_staged, TurnOutcome::Completed { report: report() });
        service.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!(
            service.run(&run1_id).unwrap().phase,
            RunPhase::Succeeded { report: report() },
            "sent run started by A must be followed to completion after sign-out"
        );

        // 1b. Time limit applies after sign-out.
        harness.engine.set_account(Some(acct_a.clone()));
        harness.clock.advance_millis(1_000);
        let run2_id = started(&service.run_now(&automation("auto_one"), &harness.ctx()).unwrap()).0.clone();
        harness.engine.set_account(None);
        service.follow(&BTreeSet::new(), &harness.ctx());
        harness.clock.advance_millis(LIMIT + 1_000);
        service.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!(
            service.run(&run2_id).unwrap().phase,
            RunPhase::Failed { reason: RunFailureReason::TooLong },
            "sent run started by A must hit its time limit after sign-out"
        );

        // 1c. Stop works after sign-out, and run_now succeeds afterwards.
        harness.engine.set_account(Some(acct_a.clone()));
        harness.clock.advance_millis(1_000);
        let run3_id = started(&service.run_now(&automation("auto_one"), &harness.ctx()).unwrap()).0.clone();
        harness.engine.set_account(None);
        assert_eq!(stopped(&mut service, &run3_id, &harness), RunPhase::Cancelled);
        harness.clock.advance_millis(1_000);
        let run4 = service.run_now(&automation("auto_one"), &harness.ctx()).unwrap();
        assert!(matches!(run4, BeginOutcome::Started { .. }));
    }

    // Case 2: Started signed out, then A signs in -> followed, stopped, run_now tells truth.
    {
        let harness = Harness::at(START);
        harness.engine.set_account(None);
        let mut service = service_with(&harness, hourly("auto_one", CatchUpPolicy::SkipMissed));

        let run1_id = started(&service.run_now(&automation("auto_one"), &harness.ctx()).unwrap()).0.clone();
        let run1_staged = service.run(&run1_id).unwrap().staged.clone();
        harness.engine.set_account(Some(acct_a.clone()));
        assert_eq!(service.run_now(&automation("auto_one"), &harness.ctx()), Err(DomainError::AlreadyRunning));
        harness.engine.finish(&run1_staged, TurnOutcome::Completed { report: report() });
        service.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!(service.run(&run1_id).unwrap().phase, RunPhase::Succeeded { report: report() });

        harness.engine.set_account(None);
        harness.clock.advance_millis(1_000);
        let run2_id = started(&service.run_now(&automation("auto_one"), &harness.ctx()).unwrap()).0.clone();
        harness.engine.set_account(Some(acct_a.clone()));
        assert_eq!(stopped(&mut service, &run2_id, &harness), RunPhase::Cancelled);
        harness.clock.advance_millis(1_000);
        assert!(matches!(
            service.run_now(&automation("auto_one"), &harness.ctx()).unwrap(),
            BeginOutcome::Started { .. }
        ));
    }

    // Case 3: Waiting run claimed by A stays frozen under B even after A's sent run finishes under B.
    {
        let harness = Harness::at(START);
        harness.engine.set_account(Some(acct_a.clone()));
        let mut service = service_with(&harness, hourly("auto_one", CatchUpPolicy::SkipMissed));
        service.upsert_task(hourly("auto_two", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();

        let active_id = started(&service.run_now(&automation("auto_one"), &harness.ctx()).unwrap()).0.clone();
        let active_staged = service.run(&active_id).unwrap().staged.clone();
        let waiting_id = started(&service.run_now(&automation("auto_two"), &harness.ctx()).unwrap()).0.clone();
        assert_eq!(service.run(&waiting_id).unwrap().phase, RunPhase::Queued);

        harness.engine.set_account(Some(acct_b.clone()));
        harness.engine.finish(&active_staged, TurnOutcome::Completed { report: report() });
        service.follow(&BTreeSet::new(), &harness.ctx());
        assert_eq!(service.run(&active_id).unwrap().phase, RunPhase::Succeeded { report: report() });
        assert_ne!(service.due_at_for(&harness.clock, &harness.zone, Some(&acct_b)), DueWork::Start);
        service.tick(&harness.ctx()).unwrap();
        assert_eq!(service.run(&waiting_id).unwrap().phase, RunPhase::Queued);
        assert_eq!(harness.engine.execution_count(), 1);
    }
}

#[test]
fn c1_1_waiting_run_is_not_freed_by_clock_setback_and_holds_its_slot_once_started() {
    // 2026-12-28 09:00 UTC+8 = 2026-12-28 01:00 UTC.
    const DEC28_0900_CST_UTC: i64 = 1_798_419_600_000;
    let harness = Harness::at(DEC28_0900_CST_UTC - 60_000);
    let mut blocker = hourly("auto_x", CatchUpPolicy::SkipMissed);
    blocker.enabled = false;
    let mut service = service_with(&harness, blocker);
    let daily_y = AutomationTask {
        id: automation("auto_y"),
        name: String::from("每日九点"),
        prompt: String::from("整理日报"),
        enabled: true,
        schedule: ScheduleSpec::cron("0 9 * * *").unwrap(),
        catch_up: CatchUpPolicy::RunOnceOnWake,
        anchor: at(DEC28_0900_CST_UTC - 60_000),
        next_due: None,
    };
    service.upsert_task(daily_y, &harness.ctx()).unwrap();

    // X holds the engine while Y comes due at 09:00 and queues.
    let x_id = started(&service.run_now(&automation("auto_x"), &harness.ctx()).unwrap()).0.clone();
    harness.clock.advance_millis(60_000);
    let queued_tick = service.tick(&harness.ctx()).unwrap();
    let (y_id, y_phase) = started(&queued_tick.started[0]);
    let y_id = y_id.clone();
    assert_eq!(y_phase, &RunPhase::Queued);
    assert_eq!(harness.engine.execution_count(), 1);

    // Wall clock is set back 10 minutes to 08:50 and polled: waiting Y was never handed over
    // and must NOT be released as belonging to another clock.
    harness.clock.shift_wall_millis(-10 * 60_000);
    service.tick(&harness.ctx()).unwrap();

    // At corrected 09:00, X finishes; Y starts once and holds its 09:00 slot so no second run is created.
    harness.clock.advance_millis(10 * 60_000);
    let x_staged = service.run(&x_id).unwrap().staged.clone();
    harness.engine.finish(&x_staged, TurnOutcome::Completed { report: report() });
    service.follow(&BTreeSet::new(), &harness.ctx());
    service.tick(&harness.ctx()).unwrap();
    let y_staged = service.run(&y_id).unwrap().staged.clone();
    harness.engine.finish(&y_staged, TurnOutcome::Completed { report: report() });
    service.follow(&BTreeSet::new(), &harness.ctx());
    service.tick(&harness.ctx()).unwrap();

    let (runs_started, posts, jobs_stopped, plans_left) = (
        harness.engine.execution_count(),
        harness.engine.stage_count(),
        harness.engine.cancels.load(Ordering::SeqCst),
        service.tasks().count(),
    );
    assert_eq!(
        (runs_started, posts, jobs_stopped, plans_left, service.history(&automation("auto_y")).len()),
        (2, 2, 0, 2, 1),
        "one time due = one run: waiting run Y must run once and hold its 09:00 slot"
    );
}

#[test]
fn c2_7_domain_run_with_cloud_job_stays_undecided_when_other_account_cannot_ask_it() {
    use codepuppy_contracts::entities::{AccountId, CloudJobId};

    let acct_a = AccountId::new("acct_a").unwrap();
    let acct_b = AccountId::new("acct_b").unwrap();
    let job_id = CloudJobId::new("job_9").unwrap();
    let harness = Harness::at(START);
    harness.engine.set_account(Some(acct_a.clone()));
    let mut service = service_with(&harness, hourly("auto_c2", CatchUpPolicy::SkipMissed));
    let run_id = started(&service.run_now(&automation("auto_c2"), &harness.ctx()).unwrap()).0.clone();
    let staged = service.run(&run_id).unwrap().staged.clone();
    service
        .record_cloud_job(
            &staged.session_id,
            LinkedCloudJob { job: job_id.clone(), state: CloudJobState::Running, steps: None },
            &harness.ctx(),
        )
        .unwrap();
    harness.engine.finish(&staged, TurnOutcome::Completed { report: report() });

    // Even if a caller passes `abandoned = {job_9}` while signed out or signed into acct_b, the run stays undecided.
    let abandoned = BTreeSet::from([job_id.clone()]);
    for other in [None, Some(acct_b)] {
        harness.engine.set_account(other);
        service.follow(&abandoned, &harness.ctx());
        assert!(!service.run(&run_id).unwrap().phase.is_terminal());
    }

    // Back under acct_a, once job_9 completes, follow settles the run cleanly.
    harness.engine.set_account(Some(acct_a));
    service
        .record_cloud_job(
            &staged.session_id,
            LinkedCloudJob { job: job_id, state: CloudJobState::Completed, steps: None },
            &harness.ctx(),
        )
        .unwrap();
    service.follow(&abandoned, &harness.ctx());
    assert_eq!(service.run(&run_id).unwrap().phase, RunPhase::Succeeded { report: report() });
}

#[test]
fn domain_cadence_engine_release_and_cloud_job_partition_follow_exact_rules() {
    use crate::{ScheduleCadence, SchedulePollStep, StartFacts};
    use codepuppy_contracts::entities::{AccountEpoch, AccountId};

    let acct_a = AccountId::new("acct_a").unwrap();
    let harness = Harness::at(START);
    harness.engine.set_account(Some(acct_a.clone()));
    let service = service_with(&harness, hourly("auto_a1", CatchUpPolicy::SkipMissed));

    // 1. ScheduleCadence wait escalation at exact literal 30,000 ms border (29,999 ms vs +1 ms = 30,000 ms).
    harness.clock.advance_millis(HOUR);
    let mut cadence = ScheduleCadence::default();
    let facts = StartFacts {
        account_known: true,
        account: Some(acct_a),
        balance_known: false,
        models_known: true,
        ..StartFacts::default()
    };
    let zone = crate::LocalZone::default();
    assert_eq!(
        cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &facts),
        Some(SchedulePollStep::AwaitBalance { record_not_started: false, refresh_balance: true })
    );
    cadence.end_turn();
    harness.clock.advance_millis(29_999);
    assert_eq!(
        cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &facts),
        Some(SchedulePollStep::AwaitBalance { record_not_started: false, refresh_balance: false })
    );
    cadence.end_turn();
    harness.clock.advance_millis(1);
    assert_eq!(
        cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &facts),
        Some(SchedulePollStep::AwaitBalance { record_not_started: true, refresh_balance: true })
    );
    cadence.end_turn();

    // 2. Schedule look rhythm at exact literal 60,000 ms (page) and 900,000 ms (background) borders per AccountEpoch.
    let epoch1 = AccountEpoch::new(1);
    assert!(cadence.begin_schedule_look(harness.clock.monotonic(), epoch1, false));
    cadence.end_schedule_look();
    harness.clock.advance_millis(59_999);
    assert_eq!(
        (
            cadence.begin_schedule_look(harness.clock.monotonic(), epoch1, true),
            cadence.begin_schedule_look(harness.clock.monotonic(), epoch1, false),
        ),
        (false, false)
    );
    harness.clock.advance_millis(1);
    assert!(cadence.begin_schedule_look(harness.clock.monotonic(), epoch1, true));
    cadence.end_schedule_look();
    harness.clock.advance_millis(899_999);
    assert!(!cadence.begin_schedule_look(harness.clock.monotonic(), epoch1, false));
    harness.clock.advance_millis(1);
    assert!(cadence.begin_schedule_look(harness.clock.monotonic(), epoch1, false));
    cadence.end_schedule_look();
}

#[test]
fn sessions_freeing_engine_releases_terminal_and_outdated_staged_runs() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_free", CatchUpPolicy::SkipMissed));
    harness.engine.end_before_next_steer(1);
    let run_id = started(&service.run_now(&automation("auto_free"), &harness.ctx()).unwrap()).0.clone();
    let staged = service.run(&run_id).unwrap().staged.clone();
    assert_eq!(service.run(&run_id).unwrap().phase, RunPhase::Staged);
    let held = [staged.session_id.clone()];
    assert_eq!(service.sessions_freeing_engine(&held, false), Vec::<codepuppy_contracts::entities::SessionId>::new());
    assert_eq!(service.sessions_freeing_engine(&held, true), vec![staged.session_id.clone()]);

    // Once terminal, frees the engine even when `engine_outdated == false`.
    harness.engine.finish(&staged, TurnOutcome::Completed { report: report() });
    service.follow(&BTreeSet::new(), &harness.ctx());
    assert_eq!(service.sessions_freeing_engine(&held, false), vec![staged.session_id]);
}

#[test]
fn unattended_told_cache_re_sends_when_engine_changes() {
    use crate::{UnattendedRun, UnattendedToldCache};
    use codepuppy_contracts::entities::{AutomationRunId, MessageId, SessionId};

    let item = UnattendedRun {
        staged: StagedPromptRef {
            run_id: AutomationRunId::new("run_u1").unwrap(),
            session_id: SessionId::new("ses_u1").unwrap(),
            message_id: MessageId::new("msg_u1").unwrap(),
        },
        workspace_directory: None,
    };
    let mut cache = UnattendedToldCache::<u64>::default();
    cache.record(1, vec![item.clone()], true, true);
    assert_eq!(
        (cache.already_told(&1, std::slice::from_ref(&item), false), cache.already_told(&2, &[item], false)),
        (Some(true), None)
    );
}

#[test]
fn cloud_job_follow_and_partition_share_single_account_rule() {
    use codepuppy_contracts::entities::{AccountId, CloudJobId};

    let acct_a = AccountId::new("acct_a").unwrap();
    let acct_b = AccountId::new("acct_b").unwrap();
    let harness = Harness::at(START);
    harness.engine.set_account(Some(acct_a.clone()));
    let mut service = service_with(&harness, hourly("auto_job", CatchUpPolicy::SkipMissed));
    let run_id = started(&service.run_now(&automation("auto_job"), &harness.ctx()).unwrap()).0.clone();
    let staged = service.run(&run_id).unwrap().staged.clone();

    let job_a = CloudJobId::new("job_a").unwrap();
    let job_gone = CloudJobId::new("job_gone").unwrap();
    for (id, state) in [(&job_a, CloudJobState::Running), (&job_gone, CloudJobState::Queued)] {
        service
            .record_cloud_job(
                &staged.session_id,
                LinkedCloudJob { job: id.clone(), state, steps: None },
                &harness.ctx(),
            )
            .unwrap();
    }
    let tracked = [(job_a.clone(), acct_a.clone())];
    assert_eq!(
        (
            AutomationService::is_cloud_job_followed(Some(&tracked), &job_a, Some(&acct_a)),
            AutomationService::is_cloud_job_followed(Some(&tracked), &job_a, Some(&acct_b)),
            AutomationService::is_cloud_job_followed(Some(&tracked), &job_a, None),
            AutomationService::is_cloud_job_followed(None, &job_a, None),
        ),
        (true, false, false, true)
    );
    assert_eq!(
        service.partition_awaited_cloud_jobs(Some(&tracked), Some(&acct_b)),
        (BTreeSet::from([job_gone.clone()]), Vec::new())
    );
    assert_eq!(
        service.partition_awaited_cloud_jobs(Some(&tracked), Some(&acct_a)),
        (BTreeSet::from([job_gone]), vec![job_a])
    );
}

#[test]
fn c_1_recovering_unfinished_run_without_account_consumes_zero_start_wait_budget() {
    use crate::{ScheduleCadence, SchedulePollStep, StartFacts};
    use codepuppy_contracts::entities::AccountId;

    let acct_a = AccountId::new("acct_a").unwrap();
    let harness = Harness::at(START);
    harness.engine.set_account(Some(acct_a.clone()));
    let mut blocker = hourly("auto_running", CatchUpPolicy::SkipMissed);
    blocker.enabled = false;
    let mut service = service_with(&harness, blocker);
    service.upsert_task(hourly("auto_due_later", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();

    // An older run is already running at T=0 while no task is due yet (next due is T + 1h).
    let old_id = started(&service.run_now(&automation("auto_running"), &harness.ctx()).unwrap()).0.clone();
    let old_staged = service.run(&old_id).unwrap().staged.clone();
    let zone = crate::LocalZone::default();
    let mut cadence = ScheduleCadence::default();

    // After FOLLOW_EVERY (5s), follow-up wants to look up the running run, while account is not restored yet (`for_start: false`).
    harness.clock.advance_millis(5_000);
    let unknown_account = StartFacts { account_known: false, ..StartFacts::default() };
    assert_eq!(
        cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &unknown_account),
        Some(SchedulePollStep::AwaitAccount { record_not_started: false })
    );
    cadence.end_turn();

    // Account becomes known, old run finishes and is settled.
    harness.engine.finish(&old_staged, TurnOutcome::Completed { report: report() });
    service.follow(&BTreeSet::new(), &harness.ctx());
    let known_with_balance = StartFacts {
        account_known: true,
        account: Some(acct_a.clone()),
        balance_known: true,
        models_known: true,
        ..StartFacts::default()
    };
    let _ = cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &known_with_balance);
    cadence.end_turn();

    // Later (at T = 1h, > 30s after the `for_start: false` lookup), `auto_due_later` becomes due for the FIRST time
    // while balance is temporarily unknown: it must refresh balance WITHOUT recording NotStarted on its first wait!
    harness.clock.advance_millis(HOUR - 5_000);
    let due_needs_balance = StartFacts {
        account_known: true,
        account: Some(acct_a),
        balance_known: false,
        models_known: true,
        ..StartFacts::default()
    };
    assert_eq!(
        cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &due_needs_balance),
        Some(SchedulePollStep::AwaitBalance { record_not_started: false, refresh_balance: true })
    );
}

#[test]
fn plan_1_waiting_time_belongs_to_waiting_run_identity_not_cadence() {
    use crate::{ScheduleCadence, SchedulePollStep, StartFacts};
    use codepuppy_contracts::entities::AccountId;

    let acct_a = AccountId::new("acct_a").unwrap();
    let harness = Harness::at(START);
    harness.engine.set_account(Some(acct_a.clone()));
    let mut service = service_with(&harness, hourly("auto_a", CatchUpPolicy::SkipMissed));
    let zone = crate::LocalZone::default();
    let mut cadence = ScheduleCadence::default();

    // 1. `auto_a` becomes due at T0 and hits AwaitAccount (`for_start: true`), starting `auto_a`'s wait.
    harness.clock.advance_millis(HOUR);
    let unknown_account = StartFacts { account_known: false, ..StartFacts::default() };
    assert_eq!(
        cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &unknown_account),
        Some(SchedulePollStep::AwaitAccount { record_not_started: false })
    );
    cadence.end_turn();

    // `auto_a` is disabled (`decide_schedule` returns `None`).
    service.set_enabled(&automation("auto_a"), false, &harness.ctx()).unwrap();
    assert_eq!(cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &unknown_account), None);

    // 35s later (> 30s), a new task `auto_b` becomes due for the first time while balance is unknown:
    // its first wait must NOT record NotStarted.
    harness.clock.advance_millis(34_000);
    let at_b = UtcTimestamp::from_epoch_millis(harness.clock.now_utc().epoch_millis() + 1_000);
    service
        .upsert_task(
            AutomationTask {
                id: automation("auto_b"),
                name: String::from("Task B"),
                prompt: String::from("run b"),
                enabled: true,
                schedule: ScheduleSpec::OnceAt { at: at_b },
                catch_up: CatchUpPolicy::RunOnceOnWake,
                anchor: at_b,
                next_due: None,
            },
            &harness.ctx(),
        )
        .unwrap();
    harness.clock.advance_millis(1_000);
    let needs_balance = StartFacts {
        account_known: true,
        account: Some(acct_a),
        balance_known: false,
        models_known: true,
        ..StartFacts::default()
    };
    let first_wait_b = cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &needs_balance);
    cadence.end_turn();

    // 2. Back-to-back switch without any `None` poll in between: `auto_b` is disabled and `auto_c` becomes due
    // 35s later; `auto_c` still gets its own full 30s wait window before `record_not_started` turns true.
    harness.clock.advance_millis(34_000);
    service.set_enabled(&automation("auto_b"), false, &harness.ctx()).unwrap();
    let at_c = UtcTimestamp::from_epoch_millis(harness.clock.now_utc().epoch_millis() + 1_000);
    service
        .upsert_task(
            AutomationTask {
                id: automation("auto_c"),
                name: String::from("Task C"),
                prompt: String::from("run c"),
                enabled: true,
                schedule: ScheduleSpec::OnceAt { at: at_c },
                catch_up: CatchUpPolicy::RunOnceOnWake,
                anchor: at_c,
                next_due: None,
            },
            &harness.ctx(),
        )
        .unwrap();
    harness.clock.advance_millis(1_000);
    let first_wait_c = cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &needs_balance);
    cadence.end_turn();

    assert_eq!(
        (first_wait_b, first_wait_c),
        (
            Some(SchedulePollStep::AwaitBalance { record_not_started: false, refresh_balance: true }),
            Some(SchedulePollStep::AwaitBalance { record_not_started: false, refresh_balance: true }),
        )
    );

    harness.clock.advance_millis(29_999);
    assert_eq!(
        cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &needs_balance),
        Some(SchedulePollStep::AwaitBalance { record_not_started: false, refresh_balance: false })
    );
    cadence.end_turn();
    harness.clock.advance_millis(1);
    assert_eq!(
        cadence.begin_turn(&service, Some(&zone), &harness.clock, false, &needs_balance),
        Some(SchedulePollStep::AwaitBalance { record_not_started: true, refresh_balance: true })
    );
    cadence.end_turn();
}

#[test]
fn guard_2_staged_waiting_and_followed_run_executes_and_bills_only_owning_account() {
    use codepuppy_contracts::entities::AccountId;

    let acct_a = AccountId::new("acct_a").unwrap();
    let acct_b = AccountId::new("acct_b").unwrap();

    let harness = Harness::at(START);
    harness.engine.set_account(Some(acct_a.clone()));
    let mut service = service_with(&harness, hourly("auto_a1", CatchUpPolicy::SkipMissed));
    service.upsert_task(hourly("auto_a2", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();
    let mut task_b = hourly("auto_b", CatchUpPolicy::SkipMissed);
    task_b.enabled = false;
    service.upsert_task(task_b, &harness.ctx()).unwrap();

    // Under Account A: `auto_a1` stages `r_a` (`RunPhase::Staged`, unsteered, 0 executions) and `auto_a2` queues `w_a`.
    harness.engine.end_before_next_steer(1);
    let r_a_id = started(&service.begin(&slot("auto_a1", START), &harness.ctx()).unwrap()).0.clone();
    let r_a_staged = service.run(&r_a_id).unwrap().staged.clone();
    let w_a_id = started(&service.begin(&slot("auto_a2", START), &harness.ctx()).unwrap()).0.clone();
    assert_eq!(
        (&service.run(&r_a_id).unwrap().phase, &service.run(&w_a_id).unwrap().phase, harness.engine.execution_count(),),
        (&RunPhase::Staged, &RunPhase::Queued, 0),
    );

    // Switch to Account B on a fresh engine before `r_a` is steered: neither `advance`, `follow`, nor `tick`
    // may steer or start Account A's staged/waiting runs on Account B's engine, while Account B's own run can execute.
    harness.engine.set_account(Some(acct_b));
    harness.engine.restart();
    let phase_after_b_advance = service.advance(&r_a_id, &harness.ctx()).unwrap();
    service.follow(&BTreeSet::new(), &harness.ctx());
    service.tick(&harness.ctx()).unwrap();
    let phase_after_b_follow = service.run(&r_a_id).unwrap().phase.clone();
    let execs_for_a_under_b = harness.engine.execution_count();

    let r_b_id = started(&service.run_now(&automation("auto_b"), &harness.ctx()).unwrap()).0.clone();
    let b_ran_under_b = matches!(service.run(&r_b_id).unwrap().phase, RunPhase::Running { .. });
    let r_b_staged = service.run(&r_b_id).unwrap().staged.clone();
    harness.engine.finish(&r_b_staged, TurnOutcome::Completed { report: report() });
    service.follow(&BTreeSet::new(), &harness.ctx());

    // Account A returns: `follow` steers `r_a` under Account A, and after `r_a` completes `tick` starts `w_a`.
    harness.engine.set_account(Some(acct_a));
    harness.engine.restart();
    service.follow(&BTreeSet::new(), &harness.ctx());
    let r_a_ran_on_a_return = matches!(service.run(&r_a_id).unwrap().phase, RunPhase::Running { .. });
    harness.engine.finish(&r_a_staged, TurnOutcome::Completed { report: report() });
    service.follow(&BTreeSet::new(), &harness.ctx());
    service.tick(&harness.ctx()).unwrap();
    let w_a_ran_on_a_return = matches!(service.run(&w_a_id).unwrap().phase, RunPhase::Running { .. });

    assert_eq!(
        (
            phase_after_b_advance,
            phase_after_b_follow,
            execs_for_a_under_b,
            b_ran_under_b,
            r_a_ran_on_a_return,
            w_a_ran_on_a_return,
        ),
        (RunPhase::Staged, RunPhase::Staged, 0, true, true, true),
    );
}

/// Settling a pause of one account once ended a run another one had started by hand, and so did switching the automation
/// off.
#[test]
fn a_stop_by_one_account_ends_no_run_of_another() {
    use codepuppy_contracts::entities::AccountId;

    let (acct_a, acct_b) = (AccountId::new("acct_a").unwrap(), AccountId::new("acct_b").unwrap());
    let harness = Harness::at(START);
    harness.engine.set_account(Some(acct_b.clone()));
    let mut service = service_with(&harness, hourly("auto_at_work", CatchUpPolicy::SkipMissed));
    for id in ["auto_b", "auto_a"] {
        service.upsert_task(hourly(id, CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();
    }
    service.run_now(&automation("auto_at_work"), &harness.ctx()).unwrap();
    let of_b = started(&service.run_now(&automation("auto_b"), &harness.ctx()).unwrap()).0.clone();
    harness.engine.set_account(Some(acct_a.clone()));
    let of_a = started(&service.run_now(&automation("auto_a"), &harness.ctx()).unwrap()).0.clone();
    let phases = |service: &AutomationService| [&of_a, &of_b].map(|run| service.run(run).unwrap().phase.clone());
    assert_eq!(phases(&service), [RunPhase::Queued, RunPhase::Queued]);
    service.set_enabled(&automation("auto_b"), false, &harness.ctx()).unwrap();
    assert_eq!(phases(&service), [RunPhase::Queued, RunPhase::Queued]);

    service.set_paused_for(Some(&acct_a), true, &harness.ctx()).unwrap();
    assert_eq!(
        (phases(&service), phases(&AutomationService::load(&harness.storage).unwrap())),
        ([RunPhase::Cancelled, RunPhase::Queued], [RunPhase::Cancelled, RunPhase::Queued]),
    );
}

/// The application ended between the record of a run and its sending. Under another account nobody can say what
/// became of it, and it kept the one place where work is done for ever.
#[test]
fn a_run_of_an_account_that_is_away_keeps_its_place_in_line_and_not_the_one_at_work() {
    use codepuppy_contracts::entities::AccountId;

    let (acct_a, acct_b) = (AccountId::new("acct_a").unwrap(), AccountId::new("acct_b").unwrap());
    let harness = Harness::at(START);
    harness.engine.set_account(Some(acct_a.clone()));
    let mut service = service_with(&harness, hourly("auto_a", CatchUpPolicy::SkipMissed));
    service.upsert_task(hourly("auto_b", CatchUpPolicy::SkipMissed), &harness.ctx()).unwrap();
    harness.engine.script_stage(StageScript::LoseReceiptNotAdmitted);
    harness.engine.unreachable_for(1);
    let of_a = started(&service.run_now(&automation("auto_a"), &harness.ctx()).unwrap()).0.clone();
    assert_eq!(service.run(&of_a).unwrap().phase, RunPhase::PendingStage);

    // The next start is one of another account, whose engine knows nothing of that run.
    harness.engine.set_account(Some(acct_b.clone()));
    harness.engine.restart();
    let mut service = AutomationService::load(&harness.storage).unwrap();
    service.recover_on_startup(&harness.ctx());
    let looked = |service: &AutomationService| service.has_unfinished_for(Some(&acct_b), true);
    let looks_on = looked(&service);
    let of_b = started(&service.run_now(&automation("auto_b"), &harness.ctx()).unwrap()).0.clone();
    let under_b = [&of_a, &of_b].map(|run| service.run(run).unwrap().phase.clone());
    let again = service.run_now(&automation("auto_a"), &harness.ctx()).is_ok();
    assert!(
        matches!(&under_b, [RunPhase::PendingStage, RunPhase::Running { .. }]) && !looks_on && again,
        "{under_b:?} looks_on={looks_on} again={again}"
    );

    // With its account it is looked up as any other: the engine has nothing of it, and it is not sent again.
    harness.engine.set_account(Some(acct_a));
    service.follow(&BTreeSet::new(), &harness.ctx());
    assert_eq!(service.run(&of_a).unwrap().phase, RunPhase::Failed { reason: RunFailureReason::NotAdmitted });
    assert_eq!(harness.engine.stages.lock().unwrap().iter().filter(|sent| sent.staged.run_id == of_a).count(), 1);
}

/// What a run answered was paid for. That it could not be read as the run ended is not that there was nothing.
#[test]
fn an_answer_that_could_not_be_read_is_read_again_until_it_was() {
    let harness = Harness::at(START);
    let mut service = service_with(&harness, hourly("auto_1", CatchUpPolicy::SkipMissed));
    let run = started(&service.run_now(&automation("auto_1"), &harness.ctx()).unwrap()).0.clone();
    let staged = service.run(&run).unwrap().staged.clone();
    *harness.engine.answer.lock().unwrap() = Some(String::from("Paid answer\nmore"));
    harness.engine.finish(&staged, TurnOutcome::Completed { report: report() });
    harness.engine.unread_answers.store(2, Ordering::SeqCst);
    let mut seen = Vec::new();
    let mut look = |service: &mut AutomationService| {
        service.follow(&BTreeSet::new(), &harness.ctx());
        let summary = service.run(&run).unwrap().summary.clone();
        seen.push((summary, service.has_unfinished_for(None, true)));
    };
    look(&mut service);
    // Also after a restart, and through as many failures as there are.
    let mut service = AutomationService::load(&harness.storage).unwrap();
    look(&mut service);
    look(&mut service);
    let read = Some(String::from("Paid answer"));
    assert_eq!(seen, [(None, true), (None, true), (read.clone(), false)]);
    assert_eq!(AutomationService::load(&harness.storage).unwrap().run(&run).unwrap().summary, read);
    assert_eq!((harness.engine.stage_count(), harness.engine.execution_count()), (1, 1), "nothing is paid again");

    // One that says nothing is done with at once.
    let run = started(&service.run_now(&automation("auto_1"), &harness.ctx()).unwrap()).0.clone();
    let staged = service.run(&run).unwrap().staged.clone();
    *harness.engine.answer.lock().unwrap() = None;
    harness.engine.finish(&staged, TurnOutcome::Completed { report: report() });
    service.follow(&BTreeSet::new(), &harness.ctx());
    assert_eq!((&service.run(&run).unwrap().summary, service.has_unfinished_for(None, true)), (&None, false));
}

/// The chat of a question goes with it, and an answer that was paid for with that. One look the engine takes half a
/// minute over is no silence yet.
#[test]
fn a_question_is_given_up_after_a_silence_and_not_after_one_look() {
    use crate::{NewTaskDraft, PendingScheduleQuestion, QuestionAnswer, QuestionFailure};

    let harness = Harness::at(START);
    let staged = StagedPromptRef {
        run_id: run_id_for(&automation("auto_question"), at(START)).unwrap(),
        session_id: harness.ids.mint_session_id().unwrap(),
        message_id: harness.ids.mint_message_id().unwrap(),
    };
    let (clock, mut draft) = (&harness.clock, NewTaskDraft::default());
    let mut question = PendingScheduleQuestion::new(staged, clock.monotonic());
    let mut hears = |after, answer| {
        clock.advance_millis(after);
        question.on_answer(&mut draft, clock.monotonic(), answer)
    };
    let given_up = Some(Err(QuestionFailure::Unavailable));
    assert_eq!(hears(1_000, QuestionAnswer::Pending), None);
    assert_eq!(hears(31_000, QuestionAnswer::Unheard), None);
    assert_eq!(hears(29_000, QuestionAnswer::Unheard), None);
    assert_eq!(hears(1_000, QuestionAnswer::Unheard), given_up);
    assert_eq!(hears(1_000, QuestionAnswer::Pending), None, "it is counted anew");
    assert_eq!(hears(40_000, QuestionAnswer::Unheard), None);
}

/// What a run left is read once, when the run is over, and again when the user wants it. Another run that is asked for
/// from there is told of once it has begun, and is not the one that is looked at.
#[test]
fn whoever_looks_at_a_run_reads_what_it_left_once_and_hears_of_the_next_one() {
    let harness = Harness::at(START);
    let ctx = harness.ctx();
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    let first = started(&service.begin(&slot("auto_brief", START), &ctx).unwrap()).0.clone();
    let mut sheet = RunSheet::new(first.clone());
    let is_due = |service: &AutomationService, sheet: &RunSheet, run: &AutomationRunId| {
        sheet.to_read(service.run(run).unwrap()).is_some()
    };
    assert!(!is_due(&service, &sheet, &first), "it goes on");
    assert_eq!(sheet.left(service.run(&first).unwrap()), RunLeft::Nothing);
    let staged = service.run(&first).unwrap().staged.clone();
    harness.engine.finish(&staged, TurnOutcome::Completed { report: report() });
    service.follow(&BTreeSet::new(), &ctx);
    let over = service.run(&first).unwrap().clone();
    assert!(is_due(&service, &sheet, &first) && sheet.left(&over) == RunLeft::Reading, "it is to be read");
    sheet.reads();
    assert!(!is_due(&service, &sheet, &first) && sheet.left(&over) == RunLeft::Reading, "it is asked for once");
    sheet.has_read(None);
    assert!(!is_due(&service, &sheet, &first), "nobody tries by itself");
    assert_eq!(sheet.left(&over), RunLeft::Unread { kept: over.summary.as_deref() });
    let failed = RunRecord {
        phase: RunPhase::Failed { reason: RunFailureReason::TurnFailed },
        summary: Some(String::from("HTTP 500")),
        ..over.clone()
    };
    assert_eq!(sheet.left(&failed), RunLeft::Unread { kept: None }, "these may be the raw words of an error");
    sheet.has_read(Some(RunRead::Gone));
    assert_eq!(sheet.left(&over), RunLeft::Gone);
    sheet.read_again();
    assert!(is_due(&service, &sheet, &first));
    sheet.has_read(Some(RunRead::Is { said: String::from("done"), files: None, unread: 0 }));
    let left = RunLeft::Is { said: "done", files: None, unread: 0 };

    let newest = |service: &AutomationService| service.newest_run(&automation("auto_brief")).cloned();
    assert!(!sheet.has_another_begun(newest(&service).as_ref()));
    sheet.asked_for_another(newest(&service));
    assert!(!sheet.has_another_begun(newest(&service).as_ref()), "it is asked for, and has not begun");
    let next = started(&service.begin(&slot("auto_brief", START + 1), &ctx).unwrap()).0.clone();
    assert!(sheet.has_another_begun(newest(&service).as_ref()));
    assert_eq!((sheet.run(), sheet.left(&over)), (&first, left));
    sheet.read_again();
    assert!(!is_due(&service, &sheet, &next), "it is another run");
}

/// Whoever looks at one run by itself is told how far it is, whether there is a reason to ask for it again, and where
/// it left what it did once there is something to find.
#[test]
fn a_run_says_how_far_it_is_and_where_it_left_what_it_did() {
    let harness = Harness::at(START);
    let ctx = harness.ctx();
    let mut service = service_with(&harness, hourly("auto_brief", CatchUpPolicy::SkipMissed));
    harness.engine.script_stage(StageScript::LoseReceiptAdmitted);
    harness.engine.unreachable_for(1);
    let run_id = started(&service.begin(&slot("auto_brief", START), &ctx).unwrap()).0.clone();
    let told = |service: &AutomationService| {
        let run = service.run(&run_id).unwrap();
        (run.stage(), run.is_unconfirmed(), run.left_in().is_some())
    };
    assert_eq!(told(&service), (RunStage::Submits, true, false), "nobody knows whether it arrived");
    service.follow(&BTreeSet::new(), &ctx);
    assert_eq!(told(&service), (RunStage::Works, false, false));
    assert_eq!(harness.engine.stage_count(), 1, "it is still that run");

    let staged = service.run(&run_id).unwrap().staged.clone();
    service.record_cloud_job(&staged.session_id, reported("job_7", CloudJobState::Running), &ctx).unwrap();
    assert_eq!(told(&service).0, RunStage::AwaitsCloud);
    service.record_cloud_job(&staged.session_id, reported("job_7", CloudJobState::Completed), &ctx).unwrap();
    assert_eq!(told(&service).0, RunStage::AwaitsCloud, "what it made is on its way");
    service.follow(&BTreeSet::from([job("job_7")]), &ctx);
    assert_eq!(told(&service).0, RunStage::Works);
    harness.engine.finish(&staged, TurnOutcome::Completed { report: report() });
    service.follow(&BTreeSet::new(), &ctx);
    assert_eq!(told(&service), (RunStage::Over, false, true));
    let left = service.run(&run_id).unwrap().left_in().unwrap();
    assert_eq!(left, (&staged.session_id, &staged.message_id, None), "its prompt, and no project it worked in");
    assert_eq!(service.newest_run(&automation("auto_brief")), Some(&run_id));

    // One no engine ever had left nothing.
    harness.engine.script_stage(StageScript::Refuse);
    let next = started(&service.begin(&slot("auto_brief", START + 1), &ctx).unwrap()).0.clone();
    let refused = service.run(&next).unwrap();
    assert_eq!((refused.stage(), refused.left_in()), (RunStage::Over, None));
    assert_eq!(service.newest_run(&automation("auto_brief")), Some(&next));
}
