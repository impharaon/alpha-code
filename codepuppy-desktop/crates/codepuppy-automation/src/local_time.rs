//! The clock on the user's wall: which local time an instant is, and how that changes with daylight
//! saving. The domain reads it from the [`ClockPort`] once and goes on with the copy, so a schedule and a
//! label of it need no system call.

use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::UtcTimestamp;

pub(crate) const MINUTE_MS: i64 = 60_000;
pub(crate) const DAY_MS: i64 = 24 * 60 * MINUTE_MS;
/// How far to both sides of now the changes of the offset are known: a schedule looks for its next time as
/// far ahead ([`crate::schedule`]). What lies beyond goes by the last one that is known.
const REACH_MS: i64 = 401 * DAY_MS;
/// No time zone changes its offset twice within this.
const STRIDE_MS: i64 = 7 * DAY_MS;

/// How far the clock on the wall is ahead of UTC, over about a year to both sides of the moment it was read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalZone {
    /// The offset before the first change, in seconds east of UTC.
    first: i32,
    /// From when on another offset holds, in order.
    changes: Vec<(i64, i32)>,
}

/// A time of the clock on the wall.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalTime {
    pub year: i64,
    /// 1 to 12.
    pub month: u8,
    /// 1 to 31.
    pub day: u8,
    /// 0 is Sunday and 6 is Saturday.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
}

impl LocalTime {
    /// Days from the first of January 1970 to the day of this time.
    pub fn day_number(&self) -> i64 {
        let year = if self.month <= 2 { self.year - 1 } else { self.year };
        let (era, year_of_era) = (year.div_euclid(400), year.rem_euclid(400));
        let month = (i64::from(self.month) + 9) % 12;
        let day_of_year = (153 * month + 2) / 5 + i64::from(self.day) - 1;
        era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468
    }

    /// The time `local_ms` milliseconds after the first of January 1970, 00:00, on the same wall.
    pub(crate) fn of(local_ms: i64) -> Self {
        let days = local_ms.div_euclid(DAY_MS);
        let minutes = local_ms.rem_euclid(DAY_MS) / MINUTE_MS;
        // Civil from days, on the proleptic Gregorian calendar.
        let shifted = days + 719_468;
        let (era, day_of_era) = (shifted.div_euclid(146_097), shifted.rem_euclid(146_097));
        let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month = (5 * day_of_year + 2) / 153;
        let day = small(day_of_year - (153 * month + 2) / 5 + 1);
        let month = small(if month < 10 { month + 3 } else { month - 9 });
        // The first of January 1970 was a Thursday.
        let weekday = small((days + 4).rem_euclid(7));
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        Self { year, month, day, weekday, hour: small(minutes / 60), minute: small(minutes % 60) }
    }
}

fn small(value: i64) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}

impl LocalZone {
    /// The zone the clock on the wall has now. It asks the system about a hundred times: never on the thread
    /// that draws.
    pub fn read(clock: &dyn ClockPort) -> Self {
        let offset = |at: i64| clock.local_offset_seconds(UtcTimestamp::from_epoch_millis(at));
        let now = clock.now_utc().epoch_millis();
        let now = now - now.rem_euclid(MINUTE_MS);
        let mut at = now.saturating_sub(REACH_MS);
        let until = now.saturating_add(REACH_MS);
        let first = offset(at);
        let (mut holds, mut changes) = (first, Vec::new());
        while at < until {
            let next = at + STRIDE_MS;
            let there = offset(next);
            if there == holds {
                at = next;
                continue;
            }
            // `before` has the offset that holds and `after` has another one, a whole number of minutes apart.
            let (mut before, mut after) = (at, next);
            while after - before > MINUTE_MS {
                let middle = before + (after - before) / MINUTE_MS / 2 * MINUTE_MS;
                if offset(middle) == holds { before = middle } else { after = middle }
            }
            (at, holds) = (after, offset(after));
            changes.push((after, holds));
        }
        Self { first, changes }
    }

    /// A wall whose clock is always `minutes` ahead of UTC.
    pub const fn fixed(minutes: i32) -> Self {
        Self { first: minutes * 60, changes: Vec::new() }
    }

    /// The offset in milliseconds at `at`, and when the next one follows.
    pub(crate) fn span(&self, at: i64) -> (i64, Option<i64>) {
        let passed = self.changes.partition_point(|(from, _)| *from <= at);
        let offset = passed.checked_sub(1).and_then(|last| self.changes.get(last)).map_or(self.first, |(_, to)| *to);
        (i64::from(offset) * 1000, self.changes.get(passed).map(|(from, _)| *from))
    }

    /// Index of the first offset transition at or after `from` (inclusive).
    pub(crate) fn transition_index_from(&self, from: i64) -> usize {
        self.changes.partition_point(|(at, _)| *at < from)
    }

    /// Offset in milliseconds held during `span_index` (before `changes[span_index]`).
    pub(crate) fn offset_at_span(&self, span_index: usize) -> i64 {
        let seconds =
            span_index.checked_sub(1).and_then(|last| self.changes.get(last)).map_or(self.first, |(_, to)| *to);
        i64::from(seconds) * 1000
    }

    /// The `index`-th transition `(utc_ms, new_offset_ms)`, if any.
    pub(crate) fn transition(&self, index: usize) -> Option<(i64, i64)> {
        self.changes.get(index).map(|&(at, seconds)| (at, i64::from(seconds) * 1000))
    }

    /// The highest wall-clock time reached at any transition strictly before `span_index`, so folded
    /// fall-back wall times that already passed are never matched a second time.
    pub(crate) fn seen_wall_before(&self, span_index: usize) -> Option<i64> {
        let mut max_wall: Option<i64> = None;
        let mut prev_offset = i64::from(self.first) * 1000;
        for &(at, next_seconds) in self.changes.iter().take(span_index) {
            if let Some(wall) = at.checked_add(prev_offset) {
                max_wall = Some(max_wall.map_or(wall, |seen| seen.max(wall)));
            }
            prev_offset = i64::from(next_seconds) * 1000;
        }
        max_wall
    }

    /// How many minutes the clock on the wall is ahead of UTC at `at`.
    pub fn offset_minutes(&self, at: UtcTimestamp) -> i16 {
        i16::try_from(self.span(at.epoch_millis()).0 / MINUTE_MS).unwrap_or_default()
    }

    /// What the clock on the wall shows at `at`.
    pub fn local(&self, at: UtcTimestamp) -> LocalTime {
        let at = at.epoch_millis();
        LocalTime::of(at.saturating_add(self.span(at).0))
    }
}
