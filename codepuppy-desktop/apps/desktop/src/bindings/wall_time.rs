//! What a clock on the wall shows: the date and the time of day where the user is.

use std::collections::BTreeMap;

use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::UtcTimestamp;

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 86_400_000;

/// How many minutes the clock on the wall is ahead of UTC at `at`. The system is asked: never on the thread that
/// draws.
pub fn offset_at(clock: &dyn ClockPort, at: UtcTimestamp) -> i16 {
    i16::try_from(clock.local_offset_seconds(at) / 60).unwrap_or_default()
}

/// A date and a time of day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WallTime {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
}

impl WallTime {
    /// What a clock that is `offset` minutes ahead of UTC shows at `at` (civil-from-days on the proleptic
    /// Gregorian calendar).
    pub fn at(at: UtcTimestamp, offset: i16) -> Self {
        let millis = at.epoch_millis().saturating_add(i64::from(offset) * MINUTE_MS);
        let seconds = millis.rem_euclid(DAY_MS) / 1000;
        let shifted = millis.div_euclid(DAY_MS) + 719_468;
        let era = shifted.div_euclid(146_097);
        let day_of_era = shifted.rem_euclid(146_097);
        let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_index = (5 * day_of_year + 2) / 153;
        let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
        Self {
            year: year_of_era + era * 400 + i64::from(month <= 2),
            month,
            day: day_of_year - (153 * month_index + 2) / 5 + 1,
            hour: seconds / 3600,
            minute: seconds / 60 % 60,
            second: seconds % 60,
        }
    }
}

/// How many minutes the clock on the wall was, or will be, ahead of UTC at the moments that are shown.
#[derive(Clone, Debug, Default)]
pub struct WallClock(BTreeMap<UtcTimestamp, i16>);

impl WallClock {
    /// Asks `clock` about `moments`, off the thread that draws.
    pub fn read(clock: &dyn ClockPort, moments: Vec<UtcTimestamp>) -> Self {
        Self(moments.into_iter().map(|moment| (moment, offset_at(clock, moment))).collect())
    }

    /// What it shows at `moment`, one of those it was read for.
    pub fn at(&self, moment: UtcTimestamp) -> WallTime {
        WallTime::at(moment, self.0.get(&moment).copied().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_on_the_wall_is_ahead_of_utc_by_its_offset() {
        let shown = |millis, offset| {
            let WallTime { year, month, day, hour, minute, second } =
                WallTime::at(UtcTimestamp::from_epoch_millis(millis), offset);
            format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
        };
        assert_eq!(shown(1_797_912_000_000, 480), "2026-12-22 12:00:00");
        assert_eq!(shown(1_797_912_000_000, 0), "2026-12-22 04:00:00");
        assert_eq!(shown(0, -210), "1969-12-31 20:30:00", "before the epoch, half an hour off");
        assert_eq!(shown(951_782_399_000, 0), "2000-02-28 23:59:59");
        assert_eq!(shown(951_782_400_000, 0), "2000-02-29 00:00:00");
        assert_eq!(shown(1_798_761_599_999, 60), "2027-01-01 00:59:59", "the year of the wall");
    }
}
