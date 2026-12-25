//! A schedule as the few choices a page offers: which days, and at what time.

use codepuppy_contracts::primitives::UtcTimestamp;

use crate::cron::CronDays;
use crate::local_time::LocalZone;
use crate::schedule::ScheduleSpec;

/// How often something comes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Repeat {
    Daily,
    Workdays,
    Weekly,
    Monthly,
    Interval,
    /// In a way none of the others says: Monday and Thursday, once. It stays as it is.
    Other,
}

/// A schedule as the choices of a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub repeat: Repeat,
    /// The hour and minute; `None` while one still has to be chosen.
    pub clock: Option<(u8, u8)>,
    /// 0 is Sunday.
    pub weekday: u8,
    /// Of the month.
    pub day: u8,
    /// Between two runs.
    pub minutes: u32,
    /// What [`Repeat::Other`] stands for.
    pub other: Option<ScheduleSpec>,
}

impl Default for Plan {
    /// Every day at nine.
    fn default() -> Self {
        Self { repeat: Repeat::Daily, clock: Some((9, 0)), weekday: 1, day: 1, minutes: 60, other: None }
    }
}

/// The intervals on offer, in minutes.
const INTERVALS: [u32; 7] = [15, 30, 60, 120, 180, 360, 720];
/// How long one run may take, in minutes.
const LIMITS: [u16; 6] = [5, 10, 15, 30, 60, 120];

impl Plan {
    /// What a page shows of `schedule`.
    pub fn of(schedule: &ScheduleSpec) -> Self {
        let other = || Self { repeat: Repeat::Other, other: Some(schedule.clone()), ..Self::default() };
        let expression = match schedule {
            ScheduleSpec::Interval { every_minutes } => {
                return Self { repeat: Repeat::Interval, minutes: *every_minutes, ..Self::default() };
            }
            ScheduleSpec::Cron { expr } => expr,
            ScheduleSpec::OnceAt { .. } => return other(),
        };
        let Some(clock) = expression.time() else { return other() };
        let plan = Self { clock: Some(clock), ..Self::default() };
        match expression.days() {
            CronDays::Every => plan,
            CronDays::Weekdays(days) if days == [1, 2, 3, 4, 5] => Self { repeat: Repeat::Workdays, ..plan },
            CronDays::Weekdays(days) if days.len() == 1 => {
                Self { repeat: Repeat::Weekly, weekday: days.first().copied().unwrap_or_default(), ..plan }
            }
            CronDays::OfMonth(day) => Self { repeat: Repeat::Monthly, day, ..plan },
            CronDays::Weekdays(_) | CronDays::Other => Self { clock: Some(clock), ..other() },
        }
    }

    /// Whether it comes at a time of the day, which can be chosen.
    pub fn has_clock(&self) -> bool {
        match self.repeat {
            Repeat::Daily | Repeat::Workdays | Repeat::Weekly | Repeat::Monthly => true,
            Repeat::Interval => false,
            Repeat::Other => matches!(&self.other, Some(ScheduleSpec::Cron { expr }) if expr.time().is_some()),
        }
    }

    /// The schedule that was chosen; `None` while the time of the day is missing.
    pub fn schedule(&self) -> Option<ScheduleSpec> {
        let at = |days: String| {
            let (hour, minute) = self.clock?;
            ScheduleSpec::cron(&format!("{minute} {hour} {days}")).ok()
        };
        match self.repeat {
            Repeat::Daily => at(String::from("* * *")),
            Repeat::Workdays => at(String::from("* * 1-5")),
            Repeat::Weekly => at(format!("* * {}", self.weekday)),
            Repeat::Monthly => at(format!("{} * *", self.day)),
            Repeat::Interval => Some(ScheduleSpec::Interval { every_minutes: self.minutes.max(1) }),
            Repeat::Other => match &self.other {
                Some(ScheduleSpec::Cron { expr }) if self.has_clock() => {
                    at(expr.expression().split(' ').skip(2).collect::<Vec<_>>().join(" "))
                }
                other => other.clone(),
            },
        }
    }

    /// How often it may come: what it is now is among it.
    pub fn repeats(&self) -> Vec<Repeat> {
        let known = [Repeat::Daily, Repeat::Workdays, Repeat::Weekly, Repeat::Monthly, Repeat::Interval];
        known.into_iter().chain(self.other.is_some().then_some(Repeat::Other)).collect()
    }

    /// The times of the day on offer: every half hour, and the one it has.
    pub fn clocks(&self) -> Vec<(u8, u8)> {
        let mut clocks: Vec<_> = (0..24).flat_map(|hour| [(hour, 0), (hour, 30)]).collect();
        clocks.extend(self.clock);
        clocks.sort_unstable();
        clocks.dedup();
        clocks
    }

    /// The days of the week on offer, from Monday.
    pub const fn weekdays() -> [u8; 7] {
        [1, 2, 3, 4, 5, 6, 0]
    }

    /// The intervals on offer, in minutes, with the one it has.
    pub fn intervals(&self) -> Vec<u32> {
        with(&INTERVALS, self.minutes)
    }
}

/// How long one run may take, in minutes: what is on offer, with `chosen`.
pub fn limits(chosen: u16) -> Vec<u16> {
    with(&LIMITS, chosen)
}

fn with<T: Copy + Ord>(offered: &[T], chosen: T) -> Vec<T> {
    let mut all = offered.to_vec();
    all.push(chosen);
    all.sort_unstable();
    all.dedup();
    all
}

/// The next `count` times of `schedule` after `now`, which is where an interval counts from.
pub fn upcoming(schedule: &ScheduleSpec, now: UtcTimestamp, zone: &LocalZone, count: usize) -> Vec<UtcTimestamp> {
    std::iter::successors(schedule.next_after(now, now, zone), |last| schedule.next_after(*last, now, zone))
        .take(count)
        .collect()
}

/// The zone whose clock on the wall the cloud goes by. It is told so with every schedule.
pub const CLOUD_ZONE: &str = "Asia/Shanghai";
const CLOUD_OFFSET_MINUTES: i32 = 480;

/// The next `count` times after `now` that the cloud comes for `schedule`; none for one it cannot come at.
pub fn upcoming_in_cloud(schedule: &ScheduleSpec, now: UtcTimestamp, count: usize) -> Vec<UtcTimestamp> {
    let schedule = cloud_cron(schedule).and_then(|expression| ScheduleSpec::cron(&expression).ok());
    let zone = LocalZone::fixed(CLOUD_OFFSET_MINUTES);
    schedule.map(|schedule| upcoming(&schedule, now, &zone, count)).unwrap_or_default()
}

/// `schedule` as the cloud takes it; `None` for one it cannot come at.
pub fn cloud_cron(schedule: &ScheduleSpec) -> Option<String> {
    match schedule {
        ScheduleSpec::Cron { expr } => Some(expr.expression().to_owned()),
        ScheduleSpec::Interval { every_minutes: minutes @ 1..60 } => Some(format!("*/{minutes} * * * *")),
        ScheduleSpec::Interval { every_minutes } => {
            // Whole hours come at the same hours of every day only when they add up to a day.
            let hours = every_minutes / 60;
            let fits = every_minutes % 60 == 0 && hours > 0 && 24 % hours == 0;
            fits.then(|| if hours == 24 { String::from("0 0 * * *") } else { format!("0 */{hours} * * *") })
        }
        ScheduleSpec::OnceAt { .. } => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn cron(expression: &str) -> ScheduleSpec {
        ScheduleSpec::cron(expression).unwrap()
    }

    #[test]
    fn a_schedule_is_shown_as_choices_and_none_is_lost() {
        let choices = [
            ("30 9 * * *", Repeat::Daily),
            ("0 9 * * 1-5", Repeat::Workdays),
            ("0 18 * * 5", Repeat::Weekly),
            ("15 7 28 * *", Repeat::Monthly),
            ("0 9 * * 1,4", Repeat::Other),
            ("0 9 1 1 *", Repeat::Other),
            ("0 9,18 * * *", Repeat::Other),
        ];
        for (expression, repeat) in choices {
            let plan = Plan::of(&cron(expression));
            assert_eq!(plan.repeat, repeat, "{expression}");
            assert_eq!(plan.schedule(), Some(cron(expression)), "{expression}");
        }
        for schedule in [ScheduleSpec::Interval { every_minutes: 45 }, ScheduleSpec::OnceAt { at: at(5) }] {
            assert_eq!(Plan::of(&schedule).schedule(), Some(schedule));
        }
    }

    fn at(millis: i64) -> UtcTimestamp {
        UtcTimestamp::from_epoch_millis(millis)
    }

    #[test]
    fn a_way_without_a_name_keeps_its_days_when_another_time_is_chosen() {
        let mut plan = Plan::of(&cron("0 9 * * 1,4"));
        assert!(plan.has_clock());
        plan.clock = Some((7, 45));
        assert_eq!(plan.schedule(), Some(cron("45 7 * * 1,4")));
        assert!(plan.clocks().contains(&(7, 45)));
        plan.clock = None;
        assert_eq!(plan.schedule(), None, "nothing is put in its place");
        assert!(!Plan::of(&cron("0 9,18 * * *")).has_clock());
    }

    #[test]
    fn what_comes_next_is_known_before_it_is_saved() {
        let zone = LocalZone::fixed(480);
        // 2026-12-22 12:00 at UTC+8.
        let now = at(1_797_912_000_000);
        const DAY: i64 = 24 * 3_600_000;
        let nine = now.epoch_millis() + 21 * 3_600_000;
        assert_eq!(upcoming(&cron("0 9 * * *"), now, &zone, 3), [at(nine), at(nine + DAY), at(nine + 2 * DAY)]);
        let hourly = ScheduleSpec::Interval { every_minutes: 60 };
        assert_eq!(
            upcoming(&hourly, now, &zone, 2),
            [at(now.epoch_millis() + 3_600_000), at(now.epoch_millis() + 7_200_000)]
        );
        // The cloud comes at the full quarters, and at nine where it counts.
        let quarterly = ScheduleSpec::Interval { every_minutes: 15 };
        let late = at(now.epoch_millis() + 7 * 60_000);
        let quarter = now.epoch_millis() + 15 * 60_000;
        assert_eq!(upcoming_in_cloud(&quarterly, late, 2), [at(quarter), at(quarter + 15 * 60_000)]);
        assert_eq!(upcoming_in_cloud(&cron("0 9 * * *"), now, 1), [at(nine)]);
        assert_eq!(upcoming_in_cloud(&ScheduleSpec::Interval { every_minutes: 90 }, now, 1), []);
    }

    #[test]
    fn the_cloud_takes_what_comes_at_the_same_times_every_day() {
        let every = |every_minutes| cloud_cron(&ScheduleSpec::Interval { every_minutes });
        assert_eq!(every(15).as_deref(), Some("*/15 * * * *"));
        assert_eq!(every(60).as_deref(), Some("0 */1 * * *"));
        assert_eq!(every(360).as_deref(), Some("0 */6 * * *"));
        assert_eq!(every(1440).as_deref(), Some("0 0 * * *"));
        assert_eq!([every(90), every(300), every(2880)], [None, None, None]);
        assert_eq!(cloud_cron(&cron("0 9 * * 1")).as_deref(), Some("0 9 * * 1"));
        assert_eq!(cloud_cron(&ScheduleSpec::OnceAt { at: at(5) }), None);
        for minutes in [15, 60, 720] {
            assert!(ScheduleSpec::cron(&every(minutes).unwrap()).is_ok());
        }
    }
}
