//! Deterministic schedules and the sleep/wake catch-up evaluator (writer `local-schedule`).
//!
//! Every computation is pure over UTC instants supplied by the caller's [`ClockPort`]; a
//! fixed offset stands for the user's time zone. A schedule yields *slots*: the exact instants
//! it is due. A run is identified by its automation and slot, so a timer that fires twice for
//! one slot cannot start two runs. After the machine sleeps through several slots, catch-up
//! fires at most once ([`CatchUpPolicy::RunOnceOnWake`]) or not at all
//! ([`CatchUpPolicy::SkipMissed`]).
//!
//! [`ClockPort`]: codepuppy_contracts::ports::ClockPort

use codepuppy_contracts::entities::AutomationId;
use codepuppy_contracts::primitives::UtcTimestamp;
use serde::{Deserialize, Serialize};

use crate::DomainError;

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;
/// Shortest interval; protects the machine from a busy loop of runs (ADR-022).
pub const MIN_INTERVAL_MINUTES: u32 = 5;
/// A slot fired within this long after it was due counts as on time, not as missed.
pub const ON_TIME_GRACE_MS: i64 = 2 * MINUTE_MS;
/// Largest UTC offset a time zone uses, in minutes.
pub const MAX_TZ_OFFSET_MINUTES: i16 = 14 * 60;
/// Upper bound on slots counted for one catch-up; the count saturates beyond it.
const MAX_COUNTED_SLOTS: u32 = 100_000;

/// When an automation is due.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ScheduleSpec {
    /// Every `every_minutes`, aligned to the task's anchor so the beat never drifts.
    Interval {
        #[serde(rename = "everyMinutes")]
        every_minutes: u32,
    },
    /// Every day at `hour:minute` in the zone `tz_offset_minutes` east of UTC.
    DailyAt {
        hour: u8,
        minute: u8,
        #[serde(rename = "tzOffsetMinutes")]
        tz_offset_minutes: i16,
    },
    /// On the weekdays of `weekdays_mask` (bit 0 Monday … bit 6 Sunday) at `hour:minute`.
    Weekly {
        #[serde(rename = "weekdaysMask")]
        weekdays_mask: u8,
        hour: u8,
        minute: u8,
        #[serde(rename = "tzOffsetMinutes")]
        tz_offset_minutes: i16,
    },
    /// Once, at this instant.
    OnceAt { at: UtcTimestamp },
}

impl ScheduleSpec {
    /// Refuses intervals under five minutes, impossible clock times, empty weekday sets and
    /// offsets no time zone uses.
    pub fn validate(&self) -> Result<(), DomainError> {
        let clock_ok =
            |hour: u8, minute: u8, offset: i16| hour < 24 && minute < 60 && offset.abs() <= MAX_TZ_OFFSET_MINUTES;
        let valid = match *self {
            Self::Interval { every_minutes } => every_minutes >= MIN_INTERVAL_MINUTES,
            Self::DailyAt { hour, minute, tz_offset_minutes } => clock_ok(hour, minute, tz_offset_minutes),
            Self::Weekly { weekdays_mask, hour, minute, tz_offset_minutes } => {
                weekdays_mask != 0 && weekdays_mask < 0x80 && clock_ok(hour, minute, tz_offset_minutes)
            }
            Self::OnceAt { .. } => true,
        };
        if valid { Ok(()) } else { Err(DomainError::InvalidSchedule) }
    }

    /// The first slot strictly after `after`. `anchor` aligns intervals (the task's creation
    /// instant). `None` when the schedule never fires again.
    pub fn next_after(&self, after: UtcTimestamp, anchor: UtcTimestamp) -> Option<UtcTimestamp> {
        let after_ms = after.epoch_millis();
        match *self {
            Self::Interval { every_minutes } => {
                let step = i64::from(every_minutes.max(1)).checked_mul(MINUTE_MS)?;
                let base = anchor.epoch_millis();
                if base > after_ms {
                    return Some(anchor);
                }
                let periods = after_ms.checked_sub(base)?.div_euclid(step).checked_add(1)?;
                base.checked_add(periods.checked_mul(step)?).map(UtcTimestamp::from_epoch_millis)
            }
            Self::DailyAt { hour, minute, tz_offset_minutes } => {
                next_local_time(after_ms, hour, minute, tz_offset_minutes, |_| true)
            }
            Self::Weekly { weekdays_mask, hour, minute, tz_offset_minutes } => {
                next_local_time(after_ms, hour, minute, tz_offset_minutes, |weekday| {
                    weekdays_mask & (1 << weekday) != 0
                })
            }
            Self::OnceAt { at } => (at > after).then_some(at),
        }
    }

    /// The slots in `[from, to]`: how many there are (saturating) and the latest one.
    pub fn slots_within(
        &self,
        from: UtcTimestamp,
        to: UtcTimestamp,
        anchor: UtcTimestamp,
    ) -> (u32, Option<UtcTimestamp>) {
        if from > to {
            return (0, None);
        }
        let Some(first) = from.epoch_millis().checked_sub(1).and_then(|before| {
            self.next_after(UtcTimestamp::from_epoch_millis(before), anchor).filter(|slot| *slot <= to)
        }) else {
            return (0, None);
        };
        if let Self::Interval { every_minutes } = *self {
            let step = i64::from(every_minutes.max(1)) * MINUTE_MS;
            let extra = (to.epoch_millis() - first.epoch_millis()).div_euclid(step);
            let count = u32::try_from(extra.saturating_add(1)).unwrap_or(u32::MAX).min(MAX_COUNTED_SLOTS);
            let last = first.checked_add_millis(extra.saturating_mul(step));
            return (count, last);
        }
        let mut count = 1u32;
        let mut last = first;
        while count < MAX_COUNTED_SLOTS {
            match self.next_after(last, anchor) {
                Some(slot) if slot <= to => {
                    count += 1;
                    last = slot;
                }
                _ => break,
            }
        }
        (count, Some(last))
    }
}

/// ISO weekday (0 Monday … 6 Sunday) of the local day starting at `local_day_ms`.
fn weekday(local_day_ms: i64) -> u32 {
    // 1970-01-01 was a Thursday (ISO weekday index 3).
    u32::try_from(local_day_ms.div_euclid(DAY_MS).checked_add(3).unwrap_or(0).rem_euclid(7)).unwrap_or(0)
}

/// The first local `hour:minute` after `after_ms` on a day whose weekday `admits`.
fn next_local_time(
    after_ms: i64,
    hour: u8,
    minute: u8,
    offset_minutes: i16,
    admits: impl Fn(u32) -> bool,
) -> Option<UtcTimestamp> {
    let offset = i64::from(offset_minutes) * MINUTE_MS;
    let local = after_ms.checked_add(offset)?;
    let day = local.div_euclid(DAY_MS).checked_mul(DAY_MS)?;
    let time = i64::from(hour) * HOUR_MS + i64::from(minute) * MINUTE_MS;
    (0..=7).find_map(|days| {
        let start = day.checked_add(DAY_MS.checked_mul(days)?)?;
        let candidate = start.checked_add(time)?;
        (candidate > local && admits(weekday(start))).then(|| UtcTimestamp::from_epoch_millis(candidate - offset))
    })
}

/// What to do when a slot comes due while a run of the same automation is still active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverlapPolicy {
    /// Drop the slot.
    #[default]
    Skip,
    /// Keep one slot waiting and run it when the active run ends.
    QueueOne,
}

/// What to do with slots missed while the machine slept or the app was closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CatchUpPolicy {
    /// Skip missed slots and wait for the next one.
    #[default]
    SkipMissed,
    /// Run once for all missed slots together.
    RunOnceOnWake,
}

/// Whether the automation already has a run in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Busy {
    Idle,
    Running,
    RunningWithQueued,
}

/// A slot chosen to run.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DueSlot {
    pub automation: AutomationId,
    pub slot: UtcTimestamp,
    /// True when the slot stands for missed slots after a sleep.
    pub catch_up: bool,
    /// How many due slots this one stands for (1 when on time).
    pub coalesced: u32,
}

/// The evaluator's decision for one automation at one instant.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DueAction {
    /// Nothing is due.
    Wait,
    /// Start a run for this slot.
    Fire(DueSlot),
    /// A run is active; keep this slot for when it ends.
    Queue(DueSlot),
    /// A run is active and the policy drops overlapping slots.
    SkipOverlap { slot: UtcTimestamp },
    /// Slots were missed and the policy skips them.
    SkipMissed { missed: u32 },
}

/// Decision and the next instant the automation is due.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DueDecision {
    pub action: DueAction,
    pub next_due: Option<UtcTimestamp>,
}

/// The schedule facts the evaluator reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScheduleState<'a> {
    pub automation: &'a AutomationId,
    pub enabled: bool,
    pub spec: ScheduleSpec,
    pub overlap: OverlapPolicy,
    pub catch_up: CatchUpPolicy,
    pub anchor: UtcTimestamp,
    pub next_due: Option<UtcTimestamp>,
}

/// Decides what is due at `now`. A wakeup at most [`ON_TIME_GRACE_MS`] after a single slot
/// fires it; anything later is catch-up and follows the catch-up policy, firing at most once
/// for the latest missed slot.
pub fn evaluate(state: &ScheduleState<'_>, now: UtcTimestamp, busy: Busy) -> DueDecision {
    let Some(due) = state.next_due.filter(|_| state.enabled) else {
        return DueDecision { action: DueAction::Wait, next_due: state.next_due };
    };
    if due > now {
        return DueDecision { action: DueAction::Wait, next_due: Some(due) };
    }
    let next_due = state.spec.next_after(now, state.anchor);
    let (count, latest) = state.spec.slots_within(due, now, state.anchor);
    let latest = latest.unwrap_or(due);
    let on_time = count <= 1 && now.epoch_millis().saturating_sub(due.epoch_millis()) <= ON_TIME_GRACE_MS;
    let slot = match (on_time, state.catch_up) {
        (true, _) => DueSlot { automation: state.automation.clone(), slot: due, catch_up: false, coalesced: 1 },
        (false, CatchUpPolicy::RunOnceOnWake) => {
            DueSlot { automation: state.automation.clone(), slot: latest, catch_up: true, coalesced: count.max(1) }
        }
        (false, CatchUpPolicy::SkipMissed) => {
            return DueDecision { action: DueAction::SkipMissed { missed: count.max(1) }, next_due };
        }
    };
    let action = match (busy, state.overlap) {
        (Busy::Idle, _) => DueAction::Fire(slot),
        (Busy::Running, OverlapPolicy::QueueOne) => DueAction::Queue(slot),
        (Busy::Running, OverlapPolicy::Skip) | (Busy::RunningWithQueued, _) => {
            DueAction::SkipOverlap { slot: slot.slot }
        }
    };
    DueDecision { action, next_due }
}
