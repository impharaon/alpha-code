//! Cron expressions of five fields: minute, hour, day of the month, month and day of the week.
//!
//! A field takes `*`, a number, `a-b`, a step after any of them (`N/step` starts at `N`) and lists of
//! those. Sunday is 0 or 7. When both the day of the month and the day of the week are given, one of the
//! two is enough, as cron has it.

use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::local_time::{DAY_MS, LocalTime, MINUTE_MS};

const HOUR_MS: i64 = 60 * MINUTE_MS;

/// A cron expression that can be read.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cron {
    expression: String,
    minutes: Values,
    hours: Values,
    days: Option<Values>,
    months: Values,
    /// 0 is Sunday and 6 is Saturday.
    weekdays: Option<Values>,
}

/// Which of the numbers 0 to 63 are in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Values(u64);

impl Values {
    fn has(self, value: u8) -> bool {
        self.0 & (1 << value) != 0
    }

    fn iter(self) -> impl Iterator<Item = u8> {
        (0..64).filter(move |value| self.has(*value))
    }

    fn only(self) -> Option<u8> {
        (self.0.count_ones() == 1).then(|| self.0.trailing_zeros()).and_then(|value| u8::try_from(value).ok())
    }
}

/// `None` for `*`, which leaves the field open.
fn field(text: &str, low: u8, high: u8) -> Result<Option<Values>, DomainError> {
    let refused = DomainError::InvalidSchedule;
    if text == "*" {
        return Ok(None);
    }
    let number = |text: &str| -> Result<u8, DomainError> {
        let is_number = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        text.parse().ok().filter(|_| is_number).ok_or(DomainError::InvalidSchedule)
    };
    let mut values = Values::default();
    for part in text.split(',') {
        let (range, step) = part.split_once('/').map_or((part, None), |(range, step)| (range, Some(step)));
        let step = step.map(|step| step.parse::<u32>().map_err(|_| DomainError::InvalidSchedule)).transpose()?;
        let (from, to) = match range.split_once('-') {
            _ if range == "*" => (low, high),
            Some((from, to)) => (number(from)?, number(to)?),
            None => (number(range)?, if step.is_some() { high } else { number(range)? }),
        };
        if from < low || to > high || from > to || step == Some(0) {
            return Err(refused);
        }
        let step = step.and_then(|step| usize::try_from(step).ok()).unwrap_or(1);
        (from..=to).step_by(step).for_each(|value| values.0 |= 1 << value);
    }
    Ok(Some(values))
}

impl Cron {
    pub fn parse(expression: &str) -> Result<Self, DomainError> {
        let parts: Vec<&str> = expression.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = parts[..] else { return Err(DomainError::InvalidSchedule) };
        let all = |low: u8, high: u8| Values((low..=high).fold(0, |values, value| values | 1 << value));
        let weekdays = field(weekday, 0, 7)?;
        // Sunday has two numbers.
        let weekdays = weekdays.map(|Values(values)| Values((values | values >> 7) & 0x7f));
        Ok(Self {
            expression: parts.join(" "),
            minutes: field(minute, 0, 59)?.unwrap_or_else(|| all(0, 59)),
            hours: field(hour, 0, 23)?.unwrap_or_else(|| all(0, 23)),
            days: field(day, 1, 31)?,
            months: field(month, 1, 12)?.unwrap_or_else(|| all(1, 12)),
            weekdays,
        })
    }

    pub fn expression(&self) -> &str {
        &self.expression
    }

    /// The hour and minute it comes at, when that is one time of the day.
    pub fn time(&self) -> Option<(u8, u8)> {
        self.hours.only().zip(self.minutes.only())
    }

    /// The days it comes on.
    pub fn days(&self) -> CronDays {
        if self.months.0.count_ones() != 12 {
            return CronDays::Other;
        }
        match (self.days, self.weekdays) {
            (None, None) => CronDays::Every,
            (None, Some(weekdays)) => CronDays::Weekdays(weekdays.iter().collect()),
            (Some(days), None) => days.only().map_or(CronDays::Other, CronDays::OfMonth),
            (Some(_), Some(_)) => CronDays::Other,
        }
    }

    /// The values each field is limited to, in order; `None` for one that is open or names all there are.
    pub fn limits(&self) -> CronLimits {
        let list = |values: Values, all: u32| (values.0.count_ones() < all).then(|| values.iter().collect());
        let days = self.days.map(|days| list(days, 31));
        let weekdays = self.weekdays.map(|weekdays| list(weekdays, 7));
        // One of the two is enough, so one that names every day leaves the other without a say.
        let is_every_day = matches!((&days, &weekdays), (Some(None), _) | (_, Some(None)));
        let limited = |days: Option<Option<Vec<u8>>>| days.flatten().filter(|_| !is_every_day);
        CronLimits {
            minutes: list(self.minutes, 60),
            hours: list(self.hours, 24),
            days: limited(days),
            months: list(self.months, 12),
            weekdays: limited(weekdays),
        }
    }

    fn comes_on(&self, day: LocalTime) -> bool {
        let by_date = self.days.map(|days| days.has(day.day));
        let by_weekday = self.weekdays.map(|weekdays| weekdays.has(day.weekday));
        let day_fits = match (by_date, by_weekday) {
            (Some(date), Some(weekday)) => date || weekday,
            (one, other) => one.or(other).unwrap_or(true),
        };
        day_fits && self.months.has(day.month)
    }

    /// The first time in `from..until` it comes, in milliseconds on one wall. `from` is a whole minute.
    pub(crate) fn first_within(&self, from: i64, until: i64) -> Option<i64> {
        let first_day = from.div_euclid(DAY_MS).checked_mul(DAY_MS)?;
        let mut day = first_day;
        while day < until {
            if self.comes_on(LocalTime::of(day)) {
                let times = self.hours.iter().flat_map(|hour| {
                    let hour = day + i64::from(hour) * HOUR_MS;
                    self.minutes.iter().map(move |minute| hour + i64::from(minute) * MINUTE_MS)
                });
                let mut times = times.skip_while(|time| *time < from);
                if let Some(time) = times.next() {
                    return (time < until).then_some(time);
                }
            }
            day = day.checked_add(DAY_MS)?;
        }
        None
    }
}

/// What a cron expression is limited to. With both `days` and `weekdays` one of the two is enough.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronLimits {
    pub minutes: Option<Vec<u8>>,
    pub hours: Option<Vec<u8>>,
    pub days: Option<Vec<u8>>,
    pub months: Option<Vec<u8>>,
    /// 0 is Sunday.
    pub weekdays: Option<Vec<u8>>,
}

/// The days a cron expression comes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CronDays {
    Every,
    /// On these days of the week, from Sunday, which is 0.
    Weekdays(Vec<u8>),
    /// On this day of every month.
    OfMonth(u8),
    /// On days that have no short name.
    Other,
}

impl TryFrom<String> for Cron {
    type Error = DomainError;

    fn try_from(expression: String) -> Result<Self, DomainError> {
        Self::parse(&expression)
    }
}

impl From<Cron> for String {
    fn from(cron: Cron) -> Self {
        cron.expression
    }
}
