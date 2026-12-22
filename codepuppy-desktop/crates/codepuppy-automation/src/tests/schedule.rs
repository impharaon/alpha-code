//! Deterministic slots, time zones, overlap and sleep/wake catch-up.

use super::{at, automation};
use crate::DomainError;
use crate::schedule::{Busy, CatchUpPolicy, DueAction, DueSlot, OverlapPolicy, ScheduleSpec, ScheduleState, evaluate};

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

#[test]
fn intervals_stay_on_the_anchor_beat() {
    let every_hour = ScheduleSpec::Interval { every_minutes: 60 };
    let anchor = at(MON_0100Z);
    assert_eq!(every_hour.next_after(at(MON_0100Z - 1), anchor), Some(anchor));
    assert_eq!(every_hour.next_after(at(MON_0100Z), anchor), Some(at(MON_0100Z + HOUR)));
    assert_eq!(every_hour.next_after(at(MON_0100Z + 90 * MINUTE), anchor), Some(at(MON_0100Z + 2 * HOUR)));
    assert_eq!(every_hour.next_after(at(MON_0100Z - 5 * HOUR), anchor), Some(anchor), "before the anchor");
}

#[test]
fn daily_and_weekly_times_follow_the_time_zone_offset() {
    let nine_in_shanghai = ScheduleSpec::DailyAt { hour: 9, minute: 0, tz_offset_minutes: 480 };
    let anchor = at(0);
    assert_eq!(nine_in_shanghai.next_after(at(MON_0030Z), anchor), Some(at(MON_0100Z)));
    assert_eq!(nine_in_shanghai.next_after(at(MON_0100Z), anchor), Some(at(MON_0100Z + 24 * HOUR)));
    assert_eq!(nine_in_shanghai.next_after(at(SUN_1600Z), anchor), Some(at(MON_0100Z)), "local midnight");

    let nine_in_new_york = ScheduleSpec::DailyAt { hour: 9, minute: 0, tz_offset_minutes: -300 };
    assert_eq!(nine_in_new_york.next_after(at(MON_1200Z), anchor), Some(at(MON_1200Z + 2 * HOUR)));

    let wed_and_fri = ScheduleSpec::Weekly { weekdays_mask: 0b001_0100, hour: 9, minute: 0, tz_offset_minutes: 480 };
    assert_eq!(wed_and_fri.next_after(at(MON_0100Z), anchor), Some(at(WED_0100Z)));
    assert_eq!(wed_and_fri.next_after(at(WED_0100Z), anchor), Some(at(FRI_0100Z)));
    let monday = ScheduleSpec::Weekly { weekdays_mask: 0b000_0001, hour: 9, minute: 0, tz_offset_minutes: 480 };
    assert_eq!(monday.next_after(at(MON_0030Z), anchor), Some(at(MON_0100Z)));
    assert_eq!(monday.next_after(at(MON_0100Z), anchor), Some(at(MON_0100Z + 7 * 24 * HOUR)));

    let once = ScheduleSpec::OnceAt { at: at(MON_0100Z) };
    assert_eq!(once.next_after(at(MON_0030Z), anchor), Some(at(MON_0100Z)));
    assert_eq!(once.next_after(at(MON_0100Z), anchor), None);
}

#[test]
fn invalid_schedules_are_refused() {
    for spec in [
        ScheduleSpec::Interval { every_minutes: 4 },
        ScheduleSpec::DailyAt { hour: 24, minute: 0, tz_offset_minutes: 0 },
        ScheduleSpec::DailyAt { hour: 9, minute: 60, tz_offset_minutes: 0 },
        ScheduleSpec::DailyAt { hour: 9, minute: 0, tz_offset_minutes: 841 },
        ScheduleSpec::Weekly { weekdays_mask: 0, hour: 9, minute: 0, tz_offset_minutes: 0 },
        ScheduleSpec::Weekly { weekdays_mask: 0x80, hour: 9, minute: 0, tz_offset_minutes: 0 },
    ] {
        assert_eq!(spec.validate(), Err(DomainError::InvalidSchedule), "{spec:?}");
    }
    assert_eq!(ScheduleSpec::Interval { every_minutes: 5 }.validate(), Ok(()));
    assert_eq!(ScheduleSpec::DailyAt { hour: 23, minute: 59, tz_offset_minutes: -840 }.validate(), Ok(()));
}

fn state<'a>(
    id: &'a codepuppy_contracts::entities::AutomationId,
    catch_up: CatchUpPolicy,
    overlap: OverlapPolicy,
) -> ScheduleState<'a> {
    ScheduleState {
        automation: id,
        enabled: true,
        spec: ScheduleSpec::Interval { every_minutes: 60 },
        overlap,
        catch_up,
        anchor: at(MON_0100Z),
        next_due: Some(at(MON_0100Z + HOUR)),
    }
}

#[test]
fn an_on_time_wakeup_fires_its_slot() {
    let id = automation("auto_hourly");
    let state = state(&id, CatchUpPolicy::SkipMissed, OverlapPolicy::Skip);
    assert_eq!(evaluate(&state, at(MON_0100Z + HOUR - 1), Busy::Idle).action, DueAction::Wait);
    let decision = evaluate(&state, at(MON_0100Z + HOUR + 30_000), Busy::Idle);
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
    let once = evaluate(&state(&id, CatchUpPolicy::RunOnceOnWake, OverlapPolicy::Skip), wake, Busy::Idle);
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

    let skipped = evaluate(&state(&id, CatchUpPolicy::SkipMissed, OverlapPolicy::Skip), wake, Busy::Idle);
    assert_eq!(skipped.action, DueAction::SkipMissed { missed: 5 });
    assert_eq!(skipped.next_due, Some(at(MON_0100Z + 6 * HOUR)));

    // One slot, but woken long after it: catch-up as well, not an on-time fire.
    let late = evaluate(
        &state(&id, CatchUpPolicy::SkipMissed, OverlapPolicy::Skip),
        at(MON_0100Z + HOUR + 10 * MINUTE),
        Busy::Idle,
    );
    assert_eq!(late.action, DueAction::SkipMissed { missed: 1 });
}

#[test]
fn overlapping_slots_are_skipped_or_queued_once() {
    let id = automation("auto_hourly");
    let now = at(MON_0100Z + HOUR);
    let skip = evaluate(&state(&id, CatchUpPolicy::SkipMissed, OverlapPolicy::Skip), now, Busy::Running);
    assert_eq!(skip.action, DueAction::SkipOverlap { slot: now });
    let queue = evaluate(&state(&id, CatchUpPolicy::SkipMissed, OverlapPolicy::QueueOne), now, Busy::Running);
    assert!(matches!(queue.action, DueAction::Queue(DueSlot { slot, .. }) if slot == now));
    let full = evaluate(&state(&id, CatchUpPolicy::SkipMissed, OverlapPolicy::QueueOne), now, Busy::RunningWithQueued);
    assert_eq!(full.action, DueAction::SkipOverlap { slot: now });
}

#[test]
fn disabled_or_finished_schedules_never_fire() {
    let id = automation("auto_hourly");
    let mut disabled = state(&id, CatchUpPolicy::RunOnceOnWake, OverlapPolicy::Skip);
    disabled.enabled = false;
    assert_eq!(evaluate(&disabled, at(MON_0100Z + 10 * HOUR), Busy::Idle).action, DueAction::Wait);
    let mut done = state(&id, CatchUpPolicy::RunOnceOnWake, OverlapPolicy::Skip);
    done.next_due = None;
    assert_eq!(evaluate(&done, at(MON_0100Z + 10 * HOUR), Busy::Idle).action, DueAction::Wait);
}
