//! When the system has to start the application, so that an automation runs while it is closed.
//!
//! The jobs name the times an automation is due, which hardly ever change: a job for the next run alone
//! would be replaced after each one, and the system tells the user of jobs it is given. One that comes when
//! nothing is due costs a look at the ledger. What is due is decided there and not by the job that came.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use codepuppy_automation::{AutomationTask, Cron, CronLimits, LocalZone, ScheduleSpec};
use codepuppy_contracts::layout::DataRootLayout;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::packaging::application_identifier;
use codepuppy_platform::system::scheduled_wake::{
    LaunchdWakes, ScheduledWakePort, WAKE_LINK, WakeJob, WakeName, WakeTime, WakeTimes,
};
use codepuppy_platform::{
    HostTarget, default_data_root, host_target, own_executable, packaged_resources, xdg_environment,
};

const MINUTE_MS: i64 = 60_000;
const HOUR: u32 = 60;
const DAY: u32 = 24 * HOUR;
const WEEK: u32 = 7 * DAY;

/// The job with the times of the clock on the wall, and the one that comes again and again.
const AT_TIMES: &str = "automations";
const AGAIN: &str = "automations-often";

/// How often the system starts the application for an interval that has no times of the day. A run is late by
/// no more than that.
const OFTEN: u32 = 15;

/// How many times one cron expression may name. One with more is started at more of them than it is due.
const MAX_TIMES: usize = 400;

/// What starts the application, and as which program.
#[derive(Clone)]
pub struct ScheduledWakes {
    pub port: Arc<dyn ScheduledWakePort>,
    pub program: PathBuf,
}

impl ScheduledWakes {
    /// The jobs of the application this program lies in, for the user's own data of `layout`. `None` for a
    /// program that lies in none, for other data, and for one the system runs from a place it made up for
    /// this once: nothing starts those by themselves.
    pub(crate) fn installed(layout: &DataRootLayout) -> Option<Self> {
        let program = own_executable()?;
        packaged_resources(&program)?;
        let is_the_users = default_data_root(layout.channel).is_ok_and(|own| own.root == layout.root);
        let stays = !program.components().any(|part| part.as_os_str() == "AppTranslocation");
        if host_target() != HostTarget::MacOs || !is_the_users || !stays {
            return None;
        }
        let home = xdg_environment().ok()?.home;
        let port = Arc::new(LaunchdWakes::of_user(application_identifier(layout.channel), &home));
        Some(Self { port, program })
    }

    /// Has the system start the application at the times of `plan` and at no others. Every job is tried,
    /// and the first refusal is what is said.
    pub(crate) fn register(&self, plan: &WakePlan) -> Result<(), SystemFailure> {
        let jobs = self.jobs(plan);
        let mut done = Ok(());
        for job in &jobs {
            done = done.and(self.port.register(job));
        }
        let registered = match self.port.registered() {
            Ok(registered) => registered,
            Err(failure) => return done.and(Err(failure)),
        };
        for wake in registered {
            if jobs.iter().all(|job| job.name != wake.name) {
                done = done.and(self.port.remove(&wake.name));
            }
        }
        done
    }

    fn jobs(&self, plan: &WakePlan) -> Vec<WakeJob> {
        let at = (!plan.at.is_empty()).then(|| (AT_TIMES, WakeTimes::At(plan.at.iter().copied().collect())));
        let again = plan.every.map(|minutes| (AGAIN, WakeTimes::Every { minutes }));
        let job = |(name, times)| {
            let arguments = vec![WAKE_LINK.to_owned()];
            Some(WakeJob { name: WakeName::new(name)?, program: self.program.clone(), arguments, times })
        };
        at.into_iter().chain(again).filter_map(job).collect()
    }
}

/// When the application has to be there. Empty while no automation comes due by itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WakePlan {
    at: BTreeSet<WakeTime>,
    /// Again and again after so many minutes.
    every: Option<u32>,
}

/// Any minute.
const ANY: WakeTime = WakeTime { month: None, day: None, weekday: None, hour: None, minute: None };

impl WakePlan {
    /// The times `tasks` are due, on the clock of `zone`. One that is switched off, paused or over is not.
    pub(crate) fn of<'a>(tasks: impl Iterator<Item = &'a AutomationTask>, zone: &LocalZone) -> Self {
        let mut plan = Self::default();
        for task in tasks.filter(|task| task.next_due.is_some()) {
            match &task.schedule {
                ScheduleSpec::Cron { expr } => plan.at.extend(times_of(expr)),
                ScheduleSpec::Interval { every_minutes } => plan.interval(*every_minutes, task.anchor, zone),
                ScheduleSpec::OnceAt { at } => {
                    let time = zone.local(whole_minute(*at));
                    let (month, day) = (Some(time.month), Some(time.day));
                    plan.at.insert(WakeTime { month, day, hour: Some(time.hour), minute: Some(time.minute), ..ANY });
                }
            }
        }
        // Whoever comes every minute needs no other time.
        if plan.at.remove(&ANY) || plan.every == Some(1) {
            plan = Self { at: BTreeSet::new(), every: Some(1) };
        }
        plan
    }

    /// Every `every` minutes from `anchor` on. The times are those of the clock now: when it is put forward or
    /// back the application registers them again, at the latest when it was started an hour off.
    fn interval(&mut self, every: u32, anchor: UtcTimestamp, zone: &LocalZone) {
        let every = every.max(1);
        let first = zone.local(whole_minute(anchor));
        let of_the_day = u32::from(first.hour) * HOUR + u32::from(first.minute);
        let part = |value: u32| u8::try_from(value).ok();
        if every.is_multiple_of(DAY) {
            let weekday = every.is_multiple_of(WEEK).then(|| from_monday(first.weekday));
            self.at.insert(WakeTime { weekday, hour: Some(first.hour), minute: Some(first.minute), ..ANY });
        } else if HOUR.is_multiple_of(every) {
            let minutes = (of_the_day % every..HOUR).step_by(every as usize);
            self.at.extend(minutes.map(|minute| WakeTime { minute: part(minute), ..ANY }));
        } else if DAY.is_multiple_of(every) {
            let times = (of_the_day % every..DAY).step_by(every as usize);
            self.at.extend(times.map(|time| WakeTime { hour: part(time / HOUR), minute: part(time % HOUR), ..ANY }));
        } else {
            let every = every.min(OFTEN);
            self.every = Some(self.every.map_or(every, |often| often.min(every)));
        }
        if every == 1 {
            self.every = Some(1);
        }
    }
}

/// The first whole minute that is not before `at`: the system knows no seconds, and started before the time
/// the application would find nothing due.
fn whole_minute(at: UtcTimestamp) -> UtcTimestamp {
    let millis = at.epoch_millis();
    UtcTimestamp::from_epoch_millis(millis.saturating_add((-millis).rem_euclid(MINUTE_MS)))
}

/// The day of the week counted from Sunday, counted from Monday.
const fn from_monday(weekday: u8) -> u8 {
    (weekday + 6) % 7
}

/// The times `cron` is due, and more where naming them all would take too many.
fn times_of(cron: &Cron) -> Vec<WakeTime> {
    let CronLimits { minutes, hours, days, months, weekdays } = cron.limits();
    let open = |values: Option<Vec<u8>>| values.map_or_else(|| vec![None], |all| all.into_iter().map(Some).collect());
    let (minutes, hours, months) = (open(minutes), open(hours), open(months));
    // A day of the month and one of the week are two ways to be due.
    let days = days.unwrap_or_default().into_iter().map(|day| (Some(day), None));
    let weekdays = weekdays.unwrap_or_default().into_iter().map(|weekday| (None, Some(from_monday(weekday))));
    let mut days: Vec<(Option<u8>, Option<u8>)> = days.chain(weekdays).collect();
    if days.is_empty() {
        days.push((None, None));
    }
    let every = |months: &[Option<u8>], days: &[(Option<u8>, Option<u8>)], hours: &[Option<u8>]| {
        let mut times = Vec::new();
        for month in months {
            for (day, weekday) in days {
                for hour in hours {
                    let at = |minute: &Option<u8>| WakeTime {
                        month: *month,
                        day: *day,
                        weekday: *weekday,
                        hour: *hour,
                        minute: *minute,
                    };
                    times.extend(minutes.iter().map(at));
                }
            }
        }
        times
    };
    if months.len() * days.len() * hours.len() * minutes.len() <= MAX_TIMES {
        every(&months, &days, &hours)
    } else if hours.len() * minutes.len() <= MAX_TIMES {
        every(&[None], &[(None, None)], &hours)
    } else {
        every(&[None], &[(None, None)], &[None])
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(super) mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use codepuppy_automation::{CatchUpPolicy, LocalTime, OverlapPolicy};
    use codepuppy_contracts::entities::AutomationId;
    use codepuppy_platform::system::scheduled_wake::{RegisteredWake, WakeState};

    use super::*;

    /// Monday 2026-12-21, 09:17:33 at UTC+8.
    const MADE: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_797_815_853_000);
    const SHANGHAI: LocalZone = LocalZone::fixed(480);

    fn task(schedule: ScheduleSpec) -> AutomationTask {
        AutomationTask {
            id: AutomationId::new("brief").unwrap(),
            name: String::from("brief"),
            prompt: String::from("write the brief"),
            enabled: true,
            next_due: schedule.next_after(MADE, MADE, &SHANGHAI),
            schedule,
            overlap: OverlapPolicy::Skip,
            catch_up: CatchUpPolicy::RunOnceOnWake,
            anchor: MADE,
            queued: None,
        }
    }

    fn cron(expression: &str) -> ScheduleSpec {
        ScheduleSpec::cron(expression).unwrap()
    }

    fn every(every_minutes: u32) -> ScheduleSpec {
        ScheduleSpec::Interval { every_minutes }
    }

    fn plan(schedules: &[ScheduleSpec]) -> WakePlan {
        let tasks: Vec<AutomationTask> = schedules.iter().cloned().map(task).collect();
        WakePlan::of(tasks.iter(), &SHANGHAI)
    }

    /// Whether the system starts the application for `at` in the minute `wall`, as `launchd.plist(5)` says.
    fn comes(at: &WakeTime, wall: &LocalTime) -> bool {
        let fits = |part: Option<u8>, now: u8| part.is_none_or(|part| part == now);
        fits(at.month, wall.month)
            && fits(at.day, wall.day)
            && fits(at.weekday, from_monday(wall.weekday))
            && fits(at.hour, wall.hour)
            && fits(at.minute, wall.minute)
    }

    #[test]
    fn the_application_is_started_in_the_first_minute_of_every_slot_and_at_no_other() {
        let schedules = [
            cron("0 9 * * *"),
            cron("30 18 * * 1-5"),
            cron("0 10 * * 0"),
            cron("0 9 15 * *"),
            cron("0 9 1,15 * 5"),
            cron("*/15 9-17 * 12 *"),
            cron("0 9 1-31 * 1"),
            every(5),
            every(60),
            every(90),
            every(720),
            every(24 * 60),
            every(7 * 24 * 60),
            ScheduleSpec::OnceAt { at: UtcTimestamp::from_epoch_millis(MADE.epoch_millis() + 90_000_000) },
        ];
        for schedule in schedules {
            let plan = plan(std::slice::from_ref(&schedule));
            assert_eq!(plan.every, None, "{schedule:?}");
            // Forty days, so that every day of the month and of the week comes.
            let until = MADE.epoch_millis() + 40 * 24 * 60 * MINUTE_MS;
            let (mut slots, mut slot) = (BTreeSet::new(), MADE);
            while let Some(next) = schedule.next_after(slot, MADE, &SHANGHAI).filter(|next| next.epoch_millis() < until)
            {
                slots.insert(whole_minute(next).epoch_millis());
                slot = next;
            }
            assert!(!slots.is_empty(), "{schedule:?}");
            let minutes = (whole_minute(MADE).epoch_millis() + MINUTE_MS..until).step_by(60_000);
            let started = minutes.filter(|minute| {
                let wall = SHANGHAI.local(UtcTimestamp::from_epoch_millis(*minute));
                plan.at.iter().any(|at| comes(at, &wall))
            });
            slots.retain(|slot| *slot > whole_minute(MADE).epoch_millis());
            assert_eq!(started.collect::<BTreeSet<i64>>(), slots, "{schedule:?}");
        }
    }

    #[test]
    fn an_interval_without_times_of_the_day_is_looked_after_often_enough() {
        assert_eq!(plan(&[every(7)]), WakePlan { at: BTreeSet::new(), every: Some(7) });
        assert_eq!(plan(&[every(100)]).every, Some(OFTEN));
        assert_eq!(plan(&[every(100), every(7)]).every, Some(7));
        let both = plan(&[every(100), cron("0 9 * * *")]);
        assert_eq!((both.at.len(), both.every), (1, Some(OFTEN)));
        // Every minute is one job, not sixty times.
        for each_minute in [every(1), cron("* * * * *")] {
            assert_eq!(plan(&[each_minute, cron("0 9 * * *")]), WakePlan { at: BTreeSet::new(), every: Some(1) });
        }
    }

    #[test]
    fn an_expression_with_too_many_times_is_started_at_more_of_them_and_misses_none() {
        for (expression, times) in [("*/2 8-19 1-15 1-6 1-5", 30 * 12), ("0-58 1-23 * * *", 59)] {
            let schedule = cron(expression);
            let plan = plan(std::slice::from_ref(&schedule));
            assert_eq!(plan.at.len(), times, "{expression}");
            let mut slot = MADE;
            for _ in 0..500 {
                slot = schedule.next_after(slot, MADE, &SHANGHAI).unwrap();
                assert!(plan.at.iter().any(|at| comes(at, &SHANGHAI.local(slot))), "{expression}: {slot:?}");
            }
        }
    }

    #[test]
    fn what_does_not_come_due_by_itself_starts_nothing() {
        let off = AutomationTask { next_due: None, ..task(cron("0 9 * * *")) };
        assert_eq!(WakePlan::of([off].iter(), &SHANGHAI), WakePlan::default());
    }

    /// The jobs the system has, and what it says to the next ones.
    #[derive(Default)]
    pub(in crate::application) struct Jobs {
        has: Mutex<Vec<WakeJob>>,
        refuses: Mutex<Option<SystemFailure>>,
        /// How often it was asked for something.
        asked: AtomicUsize,
    }

    impl Jobs {
        /// With the job an earlier run of the application left for `task`.
        pub(in crate::application) fn left_for(task: AutomationTask, zone: &LocalZone) -> Arc<Self> {
            let jobs = Arc::new(Self::default());
            let task = AutomationTask { next_due: Some(task.anchor), ..task };
            jobs.wakes().register(&WakePlan::of([task].iter(), zone)).unwrap();
            jobs.asked.store(0, Ordering::SeqCst);
            jobs
        }

        pub(in crate::application) fn wakes(self: &Arc<Self>) -> ScheduledWakes {
            ScheduledWakes { port: self.clone(), program: PathBuf::from("/Applications/Code Puppy.app") }
        }

        /// The times it starts the application at.
        pub(in crate::application) fn times(&self) -> Vec<WakeTimes> {
            self.has.lock().unwrap().iter().map(|job| job.times.clone()).collect()
        }

        pub(in crate::application) fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }

        pub(in crate::application) fn refuse(&self, refusal: Option<SystemFailure>) {
            *self.refuses.lock().unwrap() = refusal;
        }
    }

    impl ScheduledWakePort for Jobs {
        fn register(&self, job: &WakeJob) -> Result<(), SystemFailure> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if let Some(refusal) = *self.refuses.lock().unwrap() {
                return Err(refusal);
            }
            self.remove(&job.name)?;
            self.has.lock().unwrap().push(job.clone());
            Ok(())
        }

        fn remove(&self, name: &WakeName) -> Result<(), SystemFailure> {
            self.has.lock().unwrap().retain(|job| job.name != *name);
            Ok(())
        }

        fn registered(&self) -> Result<Vec<RegisteredWake>, SystemFailure> {
            let has = self.has.lock().unwrap();
            Ok(has.iter().map(|job| RegisteredWake { name: job.name.clone(), state: WakeState::Armed }).collect())
        }
    }

    #[test]
    fn the_system_has_the_jobs_of_the_last_plan_and_no_others() {
        let port = Arc::new(Jobs::default());
        let wakes = port.wakes();
        let names = || port.has.lock().unwrap().iter().map(|job| job.name.as_str().to_owned()).collect::<Vec<_>>();
        wakes.register(&plan(&[every(100), cron("0 9 * * *")])).unwrap();
        assert_eq!(names(), [AT_TIMES, AGAIN]);
        for job in port.has.lock().unwrap().iter() {
            assert_eq!((job.program.clone(), &job.arguments[..]), (wakes.program.clone(), &[WAKE_LINK.to_owned()][..]));
        }
        wakes.register(&plan(&[every(100)])).unwrap();
        assert_eq!(names(), [AGAIN]);
        // One the user turned off says so, and what is not due any more goes all the same.
        port.refuse(Some(SystemFailure::NotPermitted));
        assert_eq!(wakes.register(&plan(&[cron("0 9 * * *")])), Err(SystemFailure::NotPermitted));
        assert_eq!(names(), Vec::<String>::new());
        assert_eq!(wakes.register(&WakePlan::default()), Ok(()), "there is nothing to refuse");
    }

    #[test]
    fn a_program_that_was_just_built_or_uses_other_data_is_started_by_nobody() {
        use codepuppy_contracts::layout::{BuildChannel, DataRoot};
        // This program lies in no application, whatever data it uses.
        assert!(ScheduledWakes::installed(&default_data_root(BuildChannel::Prod).unwrap()).is_none());
        let elsewhere = DataRoot::new(std::env::temp_dir().join("cp-elsewhere")).unwrap();
        assert!(ScheduledWakes::installed(&DataRootLayout { channel: BuildChannel::Prod, root: elsewhere }).is_none());
    }
}
