//! Deterministic slots, time zones, overlap and sleep/wake catch-up.

use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::UtcTimestamp;

use super::{at, automation};
use crate::DomainError;
use crate::cron::{CronDays, CronLimits};
use crate::local_time::{LocalTime, LocalZone};
use crate::schedule::{CatchUpPolicy, DueAction, DueSlot, ScheduleSpec, ScheduleState, evaluate};

const HOUR: i64 = 3_600_000;
const MINUTE: i64 = 60_000;
/// Monday 2026-12-21 00:30 UTC (08:30 in UTC+8).
const MON_0030Z: i64 = 1_797_813_000_000;
/// Monday 2026-12-21 01:00 UTC (09:00 in UTC+8).
const MON_0100Z: i64 = 1_797_814_800_000;
/// Sunday 2026-12-20 16:00 UTC (Monday 00:00 in UTC+8).
const SUN_1600Z: i64 = 1_797_782_400_000;
/// Wednesday 2026-12-23 01:00 UTC.
const WED_0100Z: i64 = 1_797_987_600_000;
/// Friday 2026-12-25 01:00 UTC.
const FRI_0100Z: i64 = 1_798_160_400_000;
/// Monday 2026-12-21 12:00 UTC.
const MON_1200Z: i64 = 1_797_854_400_000;

const SHANGHAI: LocalZone = LocalZone::fixed(480);
/// Of the schedule every task of [`state`] has.
const HOURLY: ScheduleSpec = ScheduleSpec::Interval { every_minutes: 60 };

fn cron(expression: &str) -> ScheduleSpec {
    ScheduleSpec::cron(expression).unwrap()
}

#[test]
fn intervals_stay_on_the_anchor_beat() {
    let anchor = at(MON_0100Z);
    let next = |after| HOURLY.next_after(at(after), anchor, &SHANGHAI);
    assert_eq!(next(MON_0100Z - 1), Some(anchor));
    assert_eq!(next(MON_0100Z), Some(at(MON_0100Z + HOUR)));
    assert_eq!(next(MON_0100Z + 90 * MINUTE), Some(at(MON_0100Z + 2 * HOUR)));
    assert_eq!(next(MON_0100Z - 5 * HOUR), Some(anchor), "before the anchor");
}

/// The cases of `packages/ui-mac/src/shared/automation-schedule.ts` and what cron itself says.
#[test]
fn a_time_of_the_day_is_one_of_the_clock_on_the_wall() {
    let next = |expression: &str, after: i64, minutes: i32| {
        cron(expression).next_after(at(after), at(0), &LocalZone::fixed(minutes)).map(|slot| slot.epoch_millis())
    };
    // Every day at nine.
    assert_eq!(next("0 9 * * *", MON_0030Z, 480), Some(MON_0100Z));
    assert_eq!(next("0 9 * * *", MON_0100Z, 480), Some(MON_0100Z + 24 * HOUR), "strictly after");
    assert_eq!(next("0 9 * * *", SUN_1600Z, 480), Some(MON_0100Z), "from midnight on the wall");
    assert_eq!(next("0 9 * * *", MON_1200Z, -300), Some(MON_1200Z + 2 * HOUR));
    assert_eq!(next("0 9 * * *", MON_0030Z, 345), Some(MON_0030Z + 2 * HOUR + 45 * MINUTE), "an odd offset");
    // On days of the week, where Sunday is 0 and 7.
    assert_eq!(next("0 9 * * 3,5", MON_0100Z, 480), Some(WED_0100Z));
    assert_eq!(next("0 9 * * 3,5", WED_0100Z, 480), Some(FRI_0100Z));
    assert_eq!(next("0 9 * * 1", MON_0100Z, 480), Some(MON_0100Z + 7 * 24 * HOUR));
    assert_eq!(next("0 9 * * 1-5", FRI_0100Z, 480), Some(MON_0100Z + 7 * 24 * HOUR), "over the weekend");
    assert_eq!(next("0 0 * * 0", MON_0030Z, 480), Some(SUN_1600Z + 6 * 24 * HOUR));
    assert_eq!(next("0 0 * * 7", MON_0030Z, 480), Some(SUN_1600Z + 6 * 24 * HOUR));
    // Steps, lists and ranges.
    assert_eq!(next("*/20 * * * *", MON_0030Z + 1, 480), Some(MON_0030Z + 10 * MINUTE));
    assert_eq!(next("10/20 * * * *", MON_0030Z, 480), Some(MON_0030Z + 20 * MINUTE), "10, 30 and 50");
    assert_eq!(next("5,45 9-11/2 * * *", MON_0100Z + 45 * MINUTE, 480), Some(MON_0100Z + 2 * HOUR + 5 * MINUTE));
    // The first of the month, or a Friday: either is enough.
    assert_eq!(next("0 9 1 * *", MON_0100Z, 480), Some(MON_0100Z + 11 * 24 * HOUR));
    assert_eq!(next("0 9 1 * 5", MON_0100Z, 480), Some(FRI_0100Z));
    assert_eq!(next("0 9 25 12 *", MON_0100Z, 480), Some(FRI_0100Z));
    assert_eq!(next("0 9 30 2 *", MON_0100Z, 480), None, "a day that never comes");

    let once = ScheduleSpec::OnceAt { at: at(MON_0100Z) };
    assert_eq!(once.next_after(at(MON_0030Z), at(0), &SHANGHAI), Some(at(MON_0100Z)));
    assert_eq!(once.next_after(at(MON_0100Z), at(0), &SHANGHAI), None);
}

/// A clock whose wall hangs in New York, where the offset changes on 8 March and 1 November 2026.
struct NewYork(i64);

const MARCH_8_0700Z: i64 = 1_772_953_200_000;
const NOVEMBER_1_0600Z: i64 = 1_793_512_800_000;

impl ClockPort for NewYork {
    fn now_utc(&self) -> UtcTimestamp {
        at(self.0)
    }

    fn monotonic(&self) -> MonotonicInstant {
        MonotonicInstant::from_nanos(0)
    }

    fn local_offset_seconds(&self, at: UtcTimestamp) -> i32 {
        let summer = (MARCH_8_0700Z..NOVEMBER_1_0600Z).contains(&at.epoch_millis());
        if summer { -4 * 3600 } else { -5 * 3600 }
    }
}

#[test]
fn a_time_of_the_day_follows_the_clock_that_is_put_forward_and_back() {
    let zone = LocalZone::read(&NewYork(MARCH_8_0700Z - 40 * 24 * HOUR));
    let next = |expression: &str, after: i64| cron(expression).next_after(at(after), at(0), &zone);
    // Nine o'clock stays nine o'clock: 23 hours lie between the two.
    let saturday = MARCH_8_0700Z - 17 * HOUR;
    assert_eq!(next("0 9 * * *", saturday), Some(at(saturday + 23 * HOUR)));
    assert_eq!(zone.local(at(MARCH_8_0700Z - MINUTE)), wall(2026, 3, 8, 1, 59));
    assert_eq!(zone.local(at(MARCH_8_0700Z)), wall(2026, 3, 8, 3, 0));
    // Half past two is skipped on spring-forward and runs once at the jump (03:00 EDT = 07:00Z).
    assert_eq!(next("30 2 * * *", MARCH_8_0700Z - HOUR), Some(at(MARCH_8_0700Z)));
    assert_eq!(next("30 2 * * *", MARCH_8_0700Z), Some(at(MARCH_8_0700Z + 23 * HOUR + 30 * MINUTE)));
    // Half past one runs once per calendar day on fall-back (01:30 EDT), not a second time at 01:30 EST.
    assert_eq!(next("30 1 * * *", NOVEMBER_1_0600Z - HOUR), Some(at(NOVEMBER_1_0600Z - 30 * MINUTE)));
    assert_eq!(
        next("30 1 * * *", NOVEMBER_1_0600Z - 30 * MINUTE),
        Some(at(NOVEMBER_1_0600Z + 24 * HOUR + 30 * MINUTE))
    );
}

fn wall(year: i64, month: u8, day: u8, hour: u8, minute: u8) -> LocalTime {
    let weekday = LocalTime { year, month, day, weekday: 0, hour, minute }.day_number();
    let weekday = u8::try_from((weekday + 4).rem_euclid(7)).unwrap();
    LocalTime { year, month, day, weekday, hour, minute }
}

#[test]
fn a_day_has_the_number_it_is_made_from() {
    for days in (-200_000..200_000).step_by(37) {
        let time = LocalZone::default().local(at(days * 24 * HOUR));
        assert_eq!(time.day_number(), days, "{time:?}");
    }
    assert_eq!(SHANGHAI.local(at(MON_0100Z)), wall(2026, 12, 21, 9, 0));
    assert_eq!(SHANGHAI.local(at(MON_0100Z)).weekday, 1, "a Monday");
}

#[test]
fn invalid_schedules_are_refused() {
    assert_eq!(ScheduleSpec::Interval { every_minutes: 0 }.validate(), Err(DomainError::InvalidSchedule));
    assert_eq!(ScheduleSpec::Interval { every_minutes: 1 }.validate(), Ok(()));
    for expression in [
        "",
        "0 9 * *",
        "0 9 * * * *",
        "60 9 * * *",
        "0 24 * * *",
        "0 9 0 * *",
        "0 9 32 * *",
        "0 9 * 13 *",
        "0 9 * * 8",
        "0 9-7 * * *",
        "*/0 * * * *",
        "0 +9 * * *",
        "0 9 * * mon",
        "a b c d e",
        "1,,2 9 * * *",
        "-1 9 * * *",
    ] {
        assert_eq!(ScheduleSpec::cron(expression), Err(DomainError::InvalidSchedule), "{expression:?}");
        let stored = format!(r#"{{"kind":"cron","expr":"{expression}"}}"#);
        assert!(serde_json::from_str::<ScheduleSpec>(&stored).is_err(), "{expression:?}");
    }
    let stored = r#"{"kind":"cron","expr":"0 9 * * 1-5"}"#;
    assert_eq!(serde_json::to_string(&serde_json::from_str::<ScheduleSpec>(stored).unwrap()).unwrap(), stored);
}

#[test]
fn a_cron_expression_names_its_days_and_its_time() {
    let of = |expression: &str| {
        let cron = crate::Cron::parse(expression).unwrap();
        (cron.time(), cron.days())
    };
    assert_eq!(of("0 9 * * *"), (Some((9, 0)), CronDays::Every));
    assert_eq!(of("30 18 * * 1-5"), (Some((18, 30)), CronDays::Weekdays(vec![1, 2, 3, 4, 5])));
    assert_eq!(of("0 9 * * 7"), (Some((9, 0)), CronDays::Weekdays(vec![0])));
    assert_eq!(of("0 9 15 * *"), (Some((9, 0)), CronDays::OfMonth(15)));
    assert_eq!(of("0 9 1,15 * *"), (Some((9, 0)), CronDays::Other));
    assert_eq!(of("0 9 15 6 *"), (Some((9, 0)), CronDays::Other));
    assert_eq!(of("*/5 9 * * *").0, None);
}

#[test]
fn a_cron_expression_names_what_it_is_limited_to() {
    let limits = |expression: &str| crate::Cron::parse(expression).unwrap().limits();
    let open = CronLimits { minutes: None, hours: None, days: None, months: None, weekdays: None };
    assert_eq!(limits("* * * * *"), open);
    assert_eq!(limits("0-59 0-23 1-31 1-12 0-6"), open, "it names all there are");
    assert_eq!(
        limits("*/30 9 * * 7"),
        CronLimits { minutes: Some(vec![0, 30]), hours: Some(vec![9]), weekdays: Some(vec![0]), ..open.clone() }
    );
    let either = limits("* * 1,15 6 5");
    assert_eq!((either.days, either.months, either.weekdays), (Some(vec![1, 15]), Some(vec![6]), Some(vec![5])));
    // One of the two is enough, and one of them is every day.
    for every_day in ["* * 1-31 * 1", "* * 15 * 0-6"] {
        assert_eq!(limits(every_day), open, "{every_day}");
    }
}

fn state<'a>(id: &'a codepuppy_contracts::entities::AutomationId, catch_up: CatchUpPolicy) -> ScheduleState<'a> {
    ScheduleState {
        automation: id,
        enabled: true,
        spec: &HOURLY,
        catch_up,
        anchor: at(MON_0100Z),
        next_due: Some(at(MON_0100Z + HOUR)),
    }
}

#[test]
fn an_on_time_wakeup_fires_its_slot() {
    let id = automation("auto_hourly");
    let state = state(&id, CatchUpPolicy::SkipMissed);
    assert_eq!(evaluate(&state, at(MON_0100Z + HOUR - 1), &SHANGHAI).action, DueAction::Wait);
    let decision = evaluate(&state, at(MON_0100Z + HOUR + 30_000), &SHANGHAI);
    assert_eq!(
        decision.action,
        DueAction::Fire(DueSlot { automation: id.clone(), slot: at(MON_0100Z + HOUR), catch_up: false, coalesced: 1 })
    );
    assert_eq!(decision.next_due, Some(at(MON_0100Z + 2 * HOUR)));
}

#[test]
fn five_hours_of_sleep_fire_once_on_wake_or_not_at_all() {
    let id = automation("auto_hourly");
    // The lid closes just before the 02:00 slot and opens 5 h 10 min later: slots at
    // 02:00, 03:00, 04:00, 05:00 and 06:00 UTC were missed.
    let wake = at(MON_0100Z + HOUR + 5 * HOUR - 50 * MINUTE);
    let once = evaluate(&state(&id, CatchUpPolicy::RunOnceOnWake), wake, &SHANGHAI);
    assert_eq!(
        once.action,
        DueAction::Fire(DueSlot {
            automation: id.clone(),
            slot: at(MON_0100Z + 5 * HOUR),
            catch_up: true,
            coalesced: 5
        })
    );
    assert_eq!(once.next_due, Some(at(MON_0100Z + 6 * HOUR)));

    let skipped = evaluate(&state(&id, CatchUpPolicy::SkipMissed), wake, &SHANGHAI);
    assert_eq!(skipped.action, DueAction::SkipMissed { missed: 5 });
    assert_eq!(skipped.next_due, Some(at(MON_0100Z + 6 * HOUR)));

    // One slot, but woken long after it: catch-up as well, not an on-time fire.
    let late = evaluate(&state(&id, CatchUpPolicy::SkipMissed), at(MON_0100Z + HOUR + 10 * MINUTE), &SHANGHAI);
    assert_eq!(late.action, DueAction::SkipMissed { missed: 1 });
}

#[test]
fn disabled_or_finished_schedules_never_fire() {
    let id = automation("auto_hourly");
    let mut disabled = state(&id, CatchUpPolicy::RunOnceOnWake);
    disabled.enabled = false;
    assert_eq!(evaluate(&disabled, at(MON_0100Z + 10 * HOUR), &SHANGHAI).action, DueAction::Wait);
    let mut done = state(&id, CatchUpPolicy::RunOnceOnWake);
    done.next_due = None;
    assert_eq!(evaluate(&done, at(MON_0100Z + 10 * HOUR), &SHANGHAI).action, DueAction::Wait);
}

#[test]
fn dst_fall_back_runs_once_per_calendar_day_and_spring_forward_missing_hour_runs_once() {
    let zone = LocalZone::read(&NewYork(MARCH_8_0700Z - 40 * 24 * HOUR));
    let daily_0130 = cron("30 1 * * *");
    let daily_0230 = cron("30 2 * * *");

    // Fall-back day (2026-11-01 in New York): 01:30 EDT (05:30Z) runs once; 01:30 EST (06:30Z) is skipped.
    let first = daily_0130.next_after(at(NOVEMBER_1_0600Z - HOUR), at(0), &zone);
    assert_eq!(first, Some(at(NOVEMBER_1_0600Z - 30 * MINUTE)));
    let next_day_0130 = at(NOVEMBER_1_0600Z + 24 * HOUR + 30 * MINUTE);
    assert_eq!(daily_0130.next_after(first.unwrap(), at(0), &zone), Some(next_day_0130));
    // Even from inside the repeated hour (01:00 EST = 06:00Z), 2026-11-01 01:30 already happened.
    assert_eq!(daily_0130.next_after(at(NOVEMBER_1_0600Z), at(0), &zone), Some(next_day_0130));
    assert_eq!(
        daily_0130.slots_within(at(NOVEMBER_1_0600Z - 2 * HOUR), at(NOVEMBER_1_0600Z + 2 * HOUR), at(0), &zone),
        (1, Some(at(NOVEMBER_1_0600Z - 30 * MINUTE)))
    );

    // Spring-forward day (2026-03-08 in New York): 02:30 is in the missing hour [02:00, 03:00),
    // so it fires once at the jump (03:00 EDT = 07:00Z), then moves to the next day's 02:30 EDT.
    assert_eq!(daily_0230.next_after(at(MARCH_8_0700Z - HOUR), at(0), &zone), Some(at(MARCH_8_0700Z)));
    assert_eq!(daily_0230.next_after(at(MARCH_8_0700Z - MINUTE), at(0), &zone), Some(at(MARCH_8_0700Z)));
    assert_eq!(
        daily_0230.next_after(at(MARCH_8_0700Z), at(0), &zone),
        Some(at(MARCH_8_0700Z + 23 * HOUR + 30 * MINUTE))
    );
    assert_eq!(
        daily_0230.slots_within(at(MARCH_8_0700Z - HOUR), at(MARCH_8_0700Z + HOUR), at(0), &zone),
        (1, Some(at(MARCH_8_0700Z)))
    );
}

#[test]
fn evaluate_realigns_future_next_due_when_clock_is_set_back() {
    let id = automation("auto_daily");
    let daily = cron("0 9 * * *");
    // Clock was Dec 27 10:00 UTC+8 -> next_due stored as Dec 28 09:00 UTC+8.
    let dec25_0900 = FRI_0100Z;
    let dec25_1000 = dec25_0900 + HOUR;
    let dec26_0900 = dec25_0900 + 24 * HOUR;
    let dec28_0900 = dec25_0900 + 3 * 24 * HOUR;
    let schedule_state = ScheduleState {
        automation: &id,
        enabled: true,
        spec: &daily,
        catch_up: CatchUpPolicy::RunOnceOnWake,
        anchor: at(dec25_1000 + 2 * 24 * HOUR),
        next_due: Some(at(dec28_0900)),
    };
    let decision = evaluate(&schedule_state, at(dec25_1000), &SHANGHAI);
    assert_eq!(decision.action, DueAction::Wait);
    assert_eq!(decision.next_due, Some(at(dec26_0900)));

    // An interval created while the clock was 2 days fast also pulls back when the clock is corrected.
    let interval_state = ScheduleState {
        automation: &id,
        enabled: true,
        spec: &HOURLY,
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: at(dec25_1000 + 2 * 24 * HOUR),
        next_due: Some(at(dec25_1000 + 2 * 24 * HOUR + HOUR)),
    };
    let interval_decision = evaluate(&interval_state, at(dec25_1000), &SHANGHAI);
    assert_eq!(interval_decision.action, DueAction::Wait);
    assert_eq!(interval_decision.next_due, Some(at(dec25_1000 + HOUR)));
}

#[test]
fn dst_non_fixed_cron_follows_wall_clock_without_skipping_fall_back_or_adding_spring_run() {
    let zone = LocalZone::read(&NewYork(MARCH_8_0700Z - 30 * 24 * HOUR));

    // Fall-back night (2026-11-01 in New York): `*/15 0-6 * * *` is NOT a single fixed time of day,
    // so the repeated hour 01:00..02:00 counts twice (4 EDT slots + 4 EST slots + 02:00 EST = 9 slots).
    let every_15 = cron("*/15 0-6 * * *");
    let mut slots = Vec::new();
    let mut cursor = at(NOVEMBER_1_0600Z - 75 * MINUTE); // 00:45 EDT
    let end = at(NOVEMBER_1_0600Z + HOUR); // 02:00 EST
    while let Some(next) = every_15.next_after(cursor, at(0), &zone).filter(|slot| *slot <= end) {
        slots.push(next.epoch_millis());
        cursor = next;
    }
    assert_eq!(slots.len(), 9, "repeated fall-back hour must not be skipped for non-fixed cron: {slots:?}");
    // 01:00 EST (the repeated hour) MUST fire at NOVEMBER_1_0600Z.
    assert!(slots.contains(&NOVEMBER_1_0600Z), "01:00 EST missing: {slots:?}");
    assert!(slots.contains(&(NOVEMBER_1_0600Z + 15 * MINUTE)), "01:15 EST missing: {slots:?}");

    // Spring-forward night (2026-03-08 in New York): `30 * * * *` is NOT a single fixed time of day,
    // so missing 02:30 is simply left out and the next run after 01:30 EST is 03:30 EDT (no extra 03:00 run).
    let half_past = cron("30 * * * *");
    assert_eq!(
        half_past.next_after(at(MARCH_8_0700Z - 30 * MINUTE), at(0), &zone),
        Some(at(MARCH_8_0700Z + 30 * MINUTE)),
        "spring-forward missing hour must not produce an extra 03:00 run for non-fixed cron"
    );
}
