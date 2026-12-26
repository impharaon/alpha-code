//! Deterministic schedules and the sleep/wake catch-up evaluator (writer `local-schedule`).
//!
//! Every computation is pure over UTC instants supplied by the caller's [`ClockPort`] and the
//! [`LocalZone`] read from it: a time of the day is one of the clock on the user's wall, wherever that
//! hangs. A schedule yields *slots*: the exact instants it is due. A run is identified by its automation
//! and slot, so a timer that fires twice for one slot cannot start two runs. After the machine sleeps
//! through several slots, catch-up fires at most once ([`CatchUpPolicy::RunOnceOnWake`]) or not at all
//! ([`CatchUpPolicy::SkipMissed`]).
//!
//! [`ClockPort`]: codepuppy_contracts::ports::ClockPort

use codepuppy_contracts::entities::AutomationId;
use codepuppy_contracts::primitives::UtcTimestamp;
use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::cron::Cron;
use crate::local_time::{DAY_MS, LocalZone, MINUTE_MS};

/// Shortest interval.
pub const MIN_INTERVAL_MINUTES: u32 = 1;
/// A slot fired within this long after it was due counts as on time, not as missed.
pub const ON_TIME_GRACE_MS: i64 = 2 * MINUTE_MS;
/// Upper bound on slots counted for one catch-up; the count saturates beyond it.
const MAX_COUNTED_SLOTS: u32 = 100_000;
/// How far ahead the next time of a cron expression is looked for. One that does not come by then, like
/// the thirtieth of February, never does.
const SEARCH_LIMIT_MS: i64 = 400 * DAY_MS;

/// When an automation is due.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ScheduleSpec {
    /// Every `every_minutes`, aligned to the task's anchor so the beat never drifts.
    Interval {
        #[serde(rename = "everyMinutes")]
        every_minutes: u32,
    },
    /// At the times of the clock on the wall that `expr` names.
    Cron { expr: Cron },
    /// Once, at this instant.
    OnceAt { at: UtcTimestamp },
}

impl ScheduleSpec {
    /// The schedule of a cron expression.
    pub fn cron(expression: &str) -> Result<Self, DomainError> {
        Ok(Self::Cron { expr: Cron::parse(expression)? })
    }

    /// Refuses an interval that is none.
    pub fn validate(&self) -> Result<(), DomainError> {
        match self {
            Self::Interval { every_minutes } if *every_minutes < MIN_INTERVAL_MINUTES => {
                Err(DomainError::InvalidSchedule)
            }
            _ => Ok(()),
        }
    }

    /// The first slot strictly after `after`. `anchor` aligns intervals (the task's creation
    /// instant). `None` when the schedule never fires again.
    ///
    /// Each matching wall-clock time comes once per calendar day: on fall-back a folded hour runs
    /// once at its first occurrence, and on spring-forward a skipped hour runs once as soon as the
    /// clock jumps past it.
    pub fn next_after(&self, after: UtcTimestamp, anchor: UtcTimestamp, zone: &LocalZone) -> Option<UtcTimestamp> {
        let after_ms = after.epoch_millis();
        match self {
            Self::Interval { every_minutes } => {
                let step = i64::from((*every_minutes).max(1)).checked_mul(MINUTE_MS)?;
                let base = anchor.epoch_millis();
                if base > after_ms {
                    return Some(anchor);
                }
                let periods = after_ms.checked_sub(base)?.div_euclid(step).checked_add(1)?;
                base.checked_add(periods.checked_mul(step)?).map(UtcTimestamp::from_epoch_millis)
            }
            Self::Cron { expr } => next_on_the_wall(expr, after_ms, zone).map(UtcTimestamp::from_epoch_millis),
            Self::OnceAt { at } => (*at > after).then_some(*at),
        }
    }

    /// The slots in `[from, to]`: how many there are (saturating) and the latest one.
    pub fn slots_within(
        &self,
        from: UtcTimestamp,
        to: UtcTimestamp,
        anchor: UtcTimestamp,
        zone: &LocalZone,
    ) -> (u32, Option<UtcTimestamp>) {
        if from > to {
            return (0, None);
        }
        let Some(first) = from.epoch_millis().checked_sub(1).and_then(|before| {
            self.next_after(UtcTimestamp::from_epoch_millis(before), anchor, zone).filter(|slot| *slot <= to)
        }) else {
            return (0, None);
        };
        if let Self::Interval { every_minutes } = self {
            let step = i64::from((*every_minutes).max(1)) * MINUTE_MS;
            let extra = (to.epoch_millis() - first.epoch_millis()).div_euclid(step);
            let count = u32::try_from(extra.saturating_add(1)).unwrap_or(u32::MAX).min(MAX_COUNTED_SLOTS);
            let last = first.checked_add_millis(extra.saturating_mul(step));
            return (count, last);
        }
        let mut count = 1u32;
        let mut last = first;
        while count < MAX_COUNTED_SLOTS {
            match self.next_after(last, anchor, zone) {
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

/// The first whole minute after `after_ms` at which the clock on the wall reaches a time of `cron`.
///
/// Expressions with one fixed time of day (`Cron::time().is_some()`) fire once per calendar day across
/// DST transitions: repeated fall-back wall times below the high-water mark are skipped, and a time
/// inside a spring-forward gap fires once at the transition instant. Every other expression follows
/// the wall clock span by span: a repeated hour counts twice and a skipped hour is left out.
fn next_on_the_wall(cron: &Cron, after_ms: i64, zone: &LocalZone) -> Option<i64> {
    let mut cursor = after_ms.div_euclid(MINUTE_MS).checked_add(1)?.checked_mul(MINUTE_MS)?;
    let limit = cursor.checked_add(SEARCH_LIMIT_MS)?;
    if cron.time().is_none() {
        while cursor < limit {
            let (offset, until) = zone.span(cursor);
            let end = until.map_or(limit, |until| until.min(limit));
            if cursor < end {
                let local_from = cursor.checked_add(offset)?;
                let local_until = end.checked_add(offset)?;
                if let Some(local) = cron.first_within(local_from, local_until) {
                    return Some(local - offset);
                }
            }
            let Some(next) = until.filter(|next| *next < limit) else {
                break;
            };
            cursor = next;
        }
        return None;
    }
    let mut span_index = zone.transition_index_from(cursor);
    let mut seen_wall = zone.seen_wall_before(span_index);
    while cursor < limit {
        let offset = zone.offset_at_span(span_index);
        let next_transition = zone.transition(span_index);
        let until = next_transition.map_or(limit, |(at, _)| at.min(limit));
        if cursor < until {
            let local_from = cursor.checked_add(offset)?;
            let local_until = until.checked_add(offset)?;
            let wall_from = seen_wall.map_or(local_from, |seen| seen.max(local_from));
            if wall_from < local_until
                && let Some(local) = cron.first_within(wall_from, local_until)
            {
                return Some(local - offset);
            }
            seen_wall = Some(seen_wall.map_or(local_until, |seen| seen.max(local_until)));
        } else if let Some((at, _)) = next_transition.filter(|(at, _)| *at == cursor) {
            let wall_before = at.checked_add(offset)?;
            seen_wall = Some(seen_wall.map_or(wall_before, |seen| seen.max(wall_before)));
        }
        let Some((transition_at, next_offset)) = next_transition.filter(|(at, _)| *at < limit) else {
            break;
        };
        let wall_after = transition_at.checked_add(next_offset)?;
        if let Some(gap_start) = seen_wall.filter(|seen| *seen < wall_after)
            && cron.first_within(gap_start, wall_after).is_some()
        {
            return Some(transition_at);
        }
        seen_wall = Some(seen_wall.map_or(wall_after, |seen| seen.max(wall_after)));
        cursor = transition_at;
        span_index += 1;
    }
    None
}

/// What to do with slots missed while the machine slept or the app was closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CatchUpPolicy {
    /// Skip missed slots and wait for the next one.
    SkipMissed,
    /// Run once for all missed slots together.
    #[default]
    RunOnceOnWake,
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduleState<'a> {
    pub automation: &'a AutomationId,
    pub enabled: bool,
    pub spec: &'a ScheduleSpec,
    pub catch_up: CatchUpPolicy,
    pub anchor: UtcTimestamp,
    pub next_due: Option<UtcTimestamp>,
}

/// Decides what is due at `now`. A wakeup at most [`ON_TIME_GRACE_MS`] after a single slot
/// fires it; anything later is catch-up and follows the catch-up policy, firing at most once
/// for the latest missed slot.
pub fn evaluate(state: &ScheduleState<'_>, now: UtcTimestamp, zone: &LocalZone) -> DueDecision {
    let Some(due) = state.next_due.filter(|_| state.enabled) else {
        return DueDecision { action: DueAction::Wait, next_due: state.next_due };
    };
    if due > now {
        // After a wall-clock setback, a future `next_due` beyond the next slot from `now` pulls back
        // immediately so plans do not stand still until the old clock time comes around again.
        let anchor = match state.spec {
            ScheduleSpec::Interval { .. } if state.anchor > now => now,
            _ => state.anchor,
        };
        let next_due = state.spec.next_after(now, anchor, zone).map_or(due, |earlier| earlier.min(due));
        return DueDecision { action: DueAction::Wait, next_due: Some(next_due) };
    }
    let next_due = state.spec.next_after(now, state.anchor, zone);
    let (count, latest) = state.spec.slots_within(due, now, state.anchor, zone);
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
    DueDecision { action: DueAction::Fire(slot), next_due }
}
