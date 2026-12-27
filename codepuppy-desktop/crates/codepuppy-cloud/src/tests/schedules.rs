//! The schedules the cloud keeps. The documents are those of the platform
//! (`packages/gateway/src/routes/cloud-schedules.ts`, `toView` of `src/lib/schedules.ts`).

use codepuppy_contracts::entities::{AutomationId, CloudScheduleId};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, UtcTimestamp};
use serde_json::{Value, json};

use super::{Harness, job};
use crate::DomainError;
use crate::jobs::{CloudAnswer, CloudContext, CloudFailure, CloudJobService};
use crate::limits::CheckedLimits;
use crate::schedules::{OrphanProgress, OrphanSchedule, ScheduleForm};
use crate::tools::{CloudRequestPlanner, CloudRoute, HttpMethod, IdempotencyKey, UploadConsentLedger};

fn schedule(id: &str) -> CloudScheduleId {
    CloudScheduleId::new(id).unwrap()
}

fn form() -> ScheduleForm {
    ScheduleForm { name: String::from("周报"), cron: String::from("0 9 * * 1"), question: String::from("写周报") }
}

fn weekly() -> AutomationId {
    AutomationId::new("auto_weekly").unwrap()
}

/// The key everything about that automation goes under.
fn key() -> String {
    IdempotencyKey::for_automation(&weekly()).as_str().to_owned()
}

/// The cloud lists `schedules` next.
fn has(harness: &Harness, schedules: Value) {
    harness.transport.answer(body(&json!({ "schedules": schedules })));
}

fn view(id: &str, key: &str) -> Value {
    json!({
        "id": id, "name": "周报", "cron": "0 9 * * 1", "tz": "Asia/Shanghai",
        "envelope": { "schema_version": 1, "idempotency_key": key, "autonomy": "pipeline", "kind": "research",
                      "input": { "question": "写周报" } },
        "enabled": true, "next_fire_at": 1_784_700_000_000_i64, "last_job_id": null, "consecutive_failures": 0,
        "disabled_reason": null, "created_at": 1, "updated_at": 1,
    })
}

fn body(document: &Value) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
    Ok(CloudAnswer::Body(serde_json::to_vec(document).unwrap()))
}

fn lost() -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
    Err(MutationFailure::Ambiguous { correlation_id: String::from("req"), cause: AmbiguousCause::Timeout })
}

fn ask<T>(
    harness: &Harness,
    ask: impl FnOnce(&CloudJobService, &CloudRequestPlanner<'_>, &CloudContext<'_>) -> T,
) -> T {
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    ask(&CloudJobService::default(), &CloudRequestPlanner::new(&limits, &consents), &harness.ctx())
}

#[test]
fn a_schedule_is_made_changed_switched_and_ended() {
    let harness = Harness::new(1);
    harness.clock.move_to_zone("Asia/Shanghai", 480);
    has(&harness, json!([view("sch_other", "cp-other")]));
    harness.transport.answer(body(&view("sch_1", &key())));
    let kept = ask(&harness, |jobs, planner, ctx| jobs.make_schedule(&weekly(), &form(), true, planner, ctx)).unwrap();
    assert_eq!((kept.id, kept.enabled), (schedule("sch_1"), true));
    assert_eq!(kept.next_fire_at, Some(UtcTimestamp::from_epoch_millis(1_784_700_000_000)));
    let made = harness.transport.sent(1);
    assert_eq!((made.route(), made.method(), made.schedule()), (CloudRoute::ScheduleMake, HttpMethod::Post, None));
    let sent: Value = serde_json::from_slice(made.body()).unwrap();
    let envelope = json!({ "schema_version": 1, "idempotency_key": key(), "autonomy": "pipeline", "kind": "research",
                           "input": { "question": "写周报" } });
    let zone = "Asia/Shanghai";
    assert_eq!(sent, json!({ "name": "周报", "cron": "0 9 * * 1", "tz": zone, "envelope": envelope, "enabled": true }));

    // A change does not say whether it is on: the cloud may have switched it off meanwhile.
    let mut stopped = view("sch_1", "key");
    (stopped["enabled"], stopped["disabled_reason"]) = (json!(false), json!("consecutive_failures"));
    harness.transport.answer(body(&stopped));
    let id = schedule("sch_1");
    let kept = ask(&harness, |jobs, planner, ctx| jobs.change_schedule(&id, &form(), false, planner, ctx)).unwrap();
    assert_eq!((kept.enabled, kept.stopped_by.as_deref()), (false, Some("consecutive_failures")));
    let changed = harness.transport.sent(2);
    assert_eq!((changed.method(), changed.schedule()), (HttpMethod::Patch, Some(&id)));
    // Neither does it say where: it goes on at the times of the place it was made in.
    let said: Value = serde_json::from_slice(changed.body()).unwrap();
    assert_eq!((said.get("enabled"), said.get("tz")), (None, None));

    harness.transport.answer(body(&view("sch_1", "key")));
    assert!(ask(&harness, |jobs, planner, ctx| jobs.turn_schedule(&id, true, planner, ctx)).unwrap().enabled);
    assert_eq!(harness.transport.sent(3).body(), br#"{"enabled":true}"#);

    // One that is gone there has ended.
    harness.transport.answer(Err(MutationFailure::definite(CloudFailure::NotFound)));
    ask(&harness, |jobs, planner, ctx| jobs.end_schedule(&id, planner, ctx)).unwrap();
    assert_eq!(harness.transport.sent(4).method(), HttpMethod::Delete);
    // Nobody answers, also not to what the cloud has now.
    harness.transport.answer(lost());
    harness.transport.answer(lost());
    let ended = ask(&harness, |jobs, planner, ctx| jobs.end_schedule(&id, planner, ctx));
    assert_eq!(ended, Err(DomainError::Unreachable));
}

/// Nine o'clock is nine on the wall of whoever chose it, also where the system does not name the zone.
#[test]
fn a_time_is_told_to_the_cloud_with_the_zone_of_the_wall_it_was_chosen_at() {
    let harness = Harness::new(1);
    let id = schedule("sch_1");
    let told = || {
        harness.transport.answer(body(&view("sch_1", "key")));
        ask(&harness, |jobs, planner, ctx| jobs.change_schedule(&id, &form(), true, planner, ctx)).unwrap();
        let sent: Value =
            serde_json::from_slice(harness.transport.sent(harness.transport.send_count() - 1).body()).unwrap();
        sent["tz"].as_str().unwrap().to_owned()
    };
    for (minutes, zone) in
        [(480, "Etc/GMT-8"), (-300, "Etc/GMT+5"), (0, "Etc/GMT+0"), (330, "+05:30"), (-210, "-03:30")]
    {
        harness.clock.move_to_offset(minutes);
        assert_eq!(told(), zone);
    }
    harness.clock.move_to_zone("America/New_York", -300);
    assert_eq!(told(), "America/New_York");
}

/// It would start again and again, and nobody would know where it comes from.
#[test]
fn a_schedule_whose_answer_was_lost_is_found_and_not_made_twice() {
    let harness = Harness::new(1);
    harness.clock.move_to_zone("Asia/Shanghai", 480);
    let make = |form: &ScheduleForm| {
        ask(&harness, |jobs, planner, ctx| jobs.make_schedule(&weekly(), form, true, planner, ctx))
    };
    let sent = |route| harness.transport.sent_on(route);
    let other = || view("sch_other", "cp-other");
    has(&harness, json!([other()]));
    harness.transport.answer(lost());
    has(&harness, json!([other(), view("sch_1", &key())]));
    assert_eq!(make(&form()).unwrap().id, schedule("sch_1"));

    has(&harness, json!([other()]));
    harness.transport.answer(lost());
    has(&harness, json!([other()]));
    assert_eq!(make(&form()), Err(DomainError::Unreachable), "it was not made, and the user can try again");
    assert_eq!(sent(CloudRoute::ScheduleMake), 2);

    // Nobody heard of it at all: the next attempt has it do what is wanted by then.
    has(&harness, json!([other(), view("sch_1", &key())]));
    assert_eq!(make(&form()).unwrap().id, schedule("sch_1"));
    assert_eq!((sent(CloudRoute::ScheduleMake), sent(CloudRoute::ScheduleChange)), (2, 0));
    let later = ScheduleForm { cron: String::from("0 10 * * 1"), ..form() };
    let mut changed = view("sch_1", &key());
    changed["cron"] = json!("0 10 * * 1");
    has(&harness, json!([other(), view("sch_1", &key())]));
    harness.transport.answer(lost());
    has(&harness, json!([other(), changed]));
    assert_eq!(make(&later).unwrap().id, schedule("sch_1"));
    has(&harness, json!([view("sch_1", &key())]));
    harness.transport.answer(lost());
    has(&harness, json!([view("sch_1", &key())]));
    assert_eq!(make(&later), Err(DomainError::Unreachable), "it still does what it did");
    assert_eq!((sent(CloudRoute::ScheduleMake), sent(CloudRoute::ScheduleChange)), (2, 2));
}

/// The same for a change: this computer would show one thing and the cloud do another.
#[test]
fn a_change_whose_answer_was_lost_counts_when_the_cloud_has_it() {
    let harness = Harness::new(1);
    let key = IdempotencyKey::for_request(
        &codepuppy_contracts::ports::IdMintPort::mint_request_id(&Harness::new(1).ids).unwrap(),
    );
    let has = |schedules| has(&harness, schedules);
    let id = schedule("sch_1");
    harness.transport.answer(lost());
    has(json!([view("sch_1", key.as_str())]));
    let changed = ask(&harness, |jobs, planner, ctx| jobs.change_schedule(&id, &form(), false, planner, ctx));
    assert_eq!(changed.unwrap().id, id);
    harness.transport.answer(lost());
    has(json!([view("sch_1", "cp-before")]));
    let changed = ask(&harness, |jobs, planner, ctx| jobs.change_schedule(&id, &form(), false, planner, ctx));
    assert_eq!(changed, Err(DomainError::Unreachable), "it still does what it did");

    for (on, has_it) in [(true, true), (false, false)] {
        harness.transport.answer(lost());
        has(json!([view("sch_other", "cp-other"), view("sch_1", "cp-before")]));
        let turned = ask(&harness, |jobs, planner, ctx| jobs.turn_schedule(&id, on, planner, ctx));
        assert_eq!(turned.is_ok(), has_it, "{turned:?}");
    }

    for (left, has_ended) in [(json!([view("sch_other", "cp-other")]), true), (json!([view("sch_1", "cp")]), false)] {
        harness.transport.answer(lost());
        has(left);
        let ended = ask(&harness, |jobs, planner, ctx| jobs.end_schedule(&id, planner, ctx));
        assert_eq!(ended.is_ok(), has_ended, "{ended:?}");
    }
}

#[test]
fn a_refusal_keeps_the_code_the_cloud_gave() {
    let harness = Harness::new(1);
    let refused = CloudFailure::InvalidRequest { code: Some(String::from("schedule_limit_reached")) };
    has(&harness, json!([]));
    harness.transport.answer(Err(MutationFailure::definite(refused.clone())));
    let made = ask(&harness, |jobs, planner, ctx| jobs.make_schedule(&weekly(), &form(), true, planner, ctx));
    assert_eq!(made, Err(DomainError::Refused(refused)));
    assert_eq!(harness.transport.send_count(), 2, "nothing is looked for afterwards");
}

#[test]
fn what_ran_since_is_listed_with_the_files_it_made() {
    let harness = Harness::new(1);
    harness.transport.answer(body(&json!({ "jobs": [
        { "schedule_id": "sch_1", "job_id": "job_1", "fired_at": 1_784_600_000_000_i64, "schedule_name": "周报",
          "outcome": "dispatched" },
    ] })));
    let since = UtcTimestamp::from_epoch_millis(5);
    let fired = ask(&harness, |jobs, planner, ctx| jobs.fired_jobs(since, planner, ctx)).unwrap();
    assert_eq!((&fired[0].schedule, &fired[0].job), (&schedule("sch_1"), &job("job_1")));
    let asked = harness.transport.sent(0);
    assert_eq!(
        asked.query(),
        [("since", String::from("5")), ("origin", String::from("schedule")), ("limit", String::from("100"))]
    );

    let file = |id: &str, name: &str| {
        json!({ "schemaVersion": 1, "id": id, "name": name, "size": 3,
                "contentRef": { "kind": "http-stream", "url": format!("/v1/cloud/artifacts/{id}/content") } })
    };
    let unchecked = json!({ "id": "art_x", "name": "x" });
    let files = json!({ "job_id": "job_1", "artifacts": [file("art_1", "report.md"), unchecked] });
    harness.transport.answer(body(&files));
    let files = ask(&harness, |jobs, planner, ctx| jobs.made(&job("job_1"), planner, ctx)).unwrap();
    let files: Vec<_> = files.iter().map(|file| (file.name.as_str(), file.artifact.is_some())).collect();
    assert_eq!(files, [("report.md", true), ("x", false)]);
    assert_eq!(harness.transport.sent(1).job(), Some(&job("job_1")));
}

#[test]
fn an_answer_for_an_account_that_is_gone_is_not_used() {
    let harness = Harness::new(1);
    harness.transport.switch_account_during_next_send();
    harness.transport.answer(body(&json!({ "schedules": [view("sch_1", "key")] })));
    assert_eq!(ask(&harness, |jobs, planner, ctx| jobs.schedules(planner, ctx)), Err(DomainError::StaleEpoch));
}

/// Under I-46, an account switch in flight freezes the old schedule operation instead of deleting under stale credentials.
#[test]
fn a_schedule_made_for_an_account_that_is_gone_freezes_without_stale_delete() {
    for is_heard in [true, false] {
        let harness = Harness::new(1);
        harness.transport.switch_account_during_next_send();
        has(&harness, json!([]));
        harness.transport.answer(if is_heard { body(&view("sch_1", &key())) } else { lost() });
        let made = ask(&harness, |jobs, planner, ctx| jobs.make_schedule(&weekly(), &form(), true, planner, ctx));
        assert_eq!(made, Err(DomainError::StaleEpoch));
        assert_eq!(harness.transport.sent_on(CloudRoute::ScheduleEnd), 0, "heard: {is_heard}");
    }
}

#[test]
fn i46_schedule_account_change_freezes_without_deleting_under_stale_credentials() {
    for is_heard in [true, false] {
        let harness = Harness::new(1);
        harness.transport.switch_account_during_next_send();
        has(&harness, json!([]));
        harness.transport.answer(if is_heard { body(&view("sch_1", &key())) } else { lost() });
        let made = ask(&harness, |jobs, planner, ctx| jobs.make_schedule(&weekly(), &form(), true, planner, ctx));
        assert_eq!(made, Err(DomainError::StaleEpoch));
        assert_eq!(
            harness.transport.sent_on(CloudRoute::ScheduleEnd),
            0,
            "account switch freezes old schedule operation with 0 stale-credential DELETEs (heard: {is_heard})"
        );
    }
}

#[test]
fn c3_9_lost_create_followed_by_refused_lookup_stays_unclear() {
    let harness = Harness::new(1);
    harness.clock.move_to_zone("Asia/Shanghai", 480);
    has(&harness, json!([]));
    harness.transport.answer(lost());
    harness.transport.answer(Err(MutationFailure::definite(CloudFailure::RateLimited)));
    let made = ask(&harness, |jobs, planner, ctx| jobs.make_schedule(&weekly(), &form(), true, planner, ctx));
    assert_eq!(
        made,
        Err(DomainError::Unreachable),
        "a 429 refusal on the post-POST lookup must keep the outcome unclear (Unreachable), never Refused"
    );
    assert_eq!(
        (harness.transport.sent_on(CloudRoute::ScheduleMake), harness.transport.sent_on(CloudRoute::ScheduleEnd),),
        (1, 0)
    );
}

#[test]
fn c3_11_fired_jobs_paginates_oldest_first_with_limit_100_without_duplicates() {
    let harness = Harness::new(1);
    let page1: Vec<Value> = (0..100)
        .map(|idx| {
            json!({
                "schedule_id": "sch_1",
                "job_id": format!("job_{idx}"),
                "fired_at": 1_000 + i64::from(idx),
                "outcome": "dispatched",
            })
        })
        .collect();
    let mut page2 = vec![json!({
        "schedule_id": "sch_1",
        "job_id": "job_99",
        "fired_at": 1_099_i64,
        "outcome": "dispatched",
    })];
    for idx in 100..105 {
        page2.push(json!({
            "schedule_id": "sch_1",
            "job_id": format!("job_{idx}"),
            "fired_at": 1_000 + i64::from(idx),
            "outcome": "dispatched",
        }));
    }
    harness.transport.answer(body(&json!({ "jobs": page1 })));
    harness.transport.answer(body(&json!({ "jobs": page2 })));

    let fired =
        ask(&harness, |jobs, planner, ctx| jobs.fired_jobs(UtcTimestamp::from_epoch_millis(1_000), planner, ctx))
            .unwrap();
    assert_eq!(harness.transport.sent_on(CloudRoute::FiredJobs), 2, "must paginate until < 100 rows come back");
    assert!(
        harness.transport.sent(0).query().contains(&("limit", String::from("100"))),
        "fired_jobs must ask with limit=100"
    );
    assert_eq!(fired.len(), 105, "each of the 105 jobs must be returned once without duplicate job_99");
    assert_eq!((fired.first().unwrap().job.as_str(), fired.last().unwrap().job.as_str()), ("job_0", "job_104"));
}

#[test]
fn e_2_reconcile_orphan_live_keeps_remaining_without_deleting_when_lookup_fails() {
    let harness = Harness::new(1);
    has(&harness, json!([view("sch_1", &key())]));
    harness.transport.answer(lost());
    let orphan = OrphanSchedule { automation: weekly(), schedule: Some(schedule("sch_1")), jobs: Vec::new() };
    let progress = ask(&harness, |jobs, planner, ctx| {
        jobs.reconcile_orphan_live(&orphan, UtcTimestamp::from_epoch_millis(0), planner, ctx)
    });
    assert_eq!(
        (progress, harness.transport.sent_on(CloudRoute::ScheduleEnd)),
        (OrphanProgress::Remaining { schedule: Some(schedule("sch_1")), jobs: Vec::new() }, 0)
    );
}
