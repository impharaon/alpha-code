//! Automations page binding: projects the automation ledger the host last copied into the
//! automations page. Runs, their staging and their reconciliation belong to the automation host;
//! this binding only labels what it reads.

use codepuppy_automation::{
    AutomationService, AutomationTask, CloudJobState, LinkedCloudJob, RunFailureReason, RunPhase, RunRecord,
    ScheduleSpec,
};
use codepuppy_contracts::entities::{AutomationId, CloudJobId};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_ui::Locale;
use codepuppy_ui::components::Status;
use feature_automation::{
    AutomationRowView, ChangedTaskView, CloudJobRowView, NewTaskView, RunBadge, RunHistoryRowView, RunView, SideList,
    SideView, TaskFilter, TaskRow, ViewProps,
};

use crate::application::automation_host::{AutomationView, NEW_SCHEDULES, NewAutomation, TaskDraft};

/// The automations page, with `selected` chosen, `new` about to be made and `change` not saved yet.
/// `followed` says whether the end of a cloud job that has not ended can still arrive.
pub fn props(
    view: &AutomationView,
    selected: Option<&AutomationId>,
    (new, change): (NewAutomation, Option<TaskDraft>),
    followed: impl Fn(&CloudJobId) -> bool,
    locale: Locale,
) -> ViewProps {
    let Some(service) = view.service() else {
        return ViewProps {
            automations: Vec::new(),
            selected: None,
            history: Vec::new(),
            cloud_jobs: Vec::new(),
            new_task: None,
            changed_task: None,
        };
    };
    let snapshot = service.snapshot();
    let automations: Vec<AutomationRowView> = snapshot
        .tasks
        .iter()
        .map(|task| AutomationRowView {
            id: task.id.clone(),
            name: task.name.clone(),
            enabled: task.enabled,
            schedule: schedule_label(&task.schedule, locale),
            last_run: service.history(&task.id).last().map(|run| run_view(run, locale)),
        })
        .collect();
    let chosen = chosen(&snapshot.tasks, selected).cloned();
    let runs = chosen.as_ref().map(|id| service.history(id)).unwrap_or_default();
    let cloud_jobs = runs.last().map_or(&[][..], |run| &run.cloud_jobs);
    let cloud_jobs = cloud_jobs.iter().rev().map(|linked| cloud_view(linked, &followed)).collect();
    let history =
        runs.iter().rev().map(|run| RunHistoryRowView { run: run_view(run, locale), label: when(run, locale) });
    let history = history.collect();
    let new_task = NewTaskView {
        typed: new.typed,
        message: new.message,
        schedules: NEW_SCHEDULES.iter().map(|schedule| schedule_label(schedule, locale)).collect(),
        schedule: new.schedule,
    };
    let changed_task = change.map(|change| ChangedTaskView {
        id: change.id,
        name: change.name,
        instructions: change.prompt,
        field: change.field,
        schedules: change.schedules.iter().map(|schedule| schedule_label(schedule, locale)).collect(),
        schedule: change.schedule,
    });
    ViewProps { automations, selected: chosen, history, cloud_jobs, new_task: Some(new_task), changed_task }
}

/// The one of `tasks` the page shows: the selected one, or else the first.
fn chosen<'a>(tasks: &'a [AutomationTask], selected: Option<&AutomationId>) -> Option<&'a AutomationId> {
    let listed = tasks.iter().find(|task| Some(&task.id) == selected);
    listed.or_else(|| tasks.first()).map(|task| &task.id)
}

/// The clock on the wall `offset_minutes` ahead of UTC, now.
#[derive(Clone, Copy, Debug)]
pub struct Wall {
    pub now: UtcTimestamp,
    pub offset_minutes: i16,
}

impl Wall {
    /// `at` as this clock has it.
    fn local(self, at: UtcTimestamp) -> UtcTimestamp {
        UtcTimestamp::from_epoch_millis(at.epoch_millis() + i64::from(self.offset_minutes) * 60_000)
    }
}

/// The automations as the sidebar lists them: those of `filter`, with the one the page shows.
pub fn side(
    view: &AutomationView,
    filter: TaskFilter,
    selected: Option<&AutomationId>,
    wall: Wall,
    locale: Locale,
) -> SideView {
    let tasks = view.service().map(|service| service.snapshot().tasks).unwrap_or_default();
    // The cloud starts none of them.
    let is_in_cloud = false;
    let counts = TaskFilter::ALL.map(|filter| if filter.has(is_in_cloud) { tasks.len() } else { 0 });
    let list = match view.service() {
        None => SideList::Unreadable,
        Some(_) if !view.is_read() => SideList::Loading,
        Some(service) => {
            let shown = chosen(&tasks, selected);
            let row = |task: &AutomationTask| {
                let (status, detail) = row_words(service, task, wall, locale);
                let (id, name, is_shown) = (task.id.clone(), task.name.clone(), shown == Some(&task.id));
                TaskRow { id, name, detail, status, is_in_cloud, is_shown }
            };
            SideList::Tasks(tasks.iter().filter(|_| filter.has(is_in_cloud)).map(row).collect())
        }
    };
    SideView { list, filter, counts }
}

/// How many automations that are on failed when they last ran.
pub fn failed(view: &AutomationView) -> usize {
    let Some(service) = view.service() else { return 0 };
    let has_failed = |task: &&AutomationTask| last_failure(service, task).is_some();
    service.snapshot().tasks.iter().filter(has_failed).count()
}

/// The last run of `task`, if it failed and nothing says something newer.
fn last_failure<'a>(service: &'a AutomationService, task: &AutomationTask) -> Option<&'a RunRecord> {
    let last = service.history(&task.id).pop()?;
    (task.enabled && matches!(last.phase, RunPhase::Failed { .. })).then_some(last)
}

/// The dot of `task` in the sidebar and the words under its name.
fn row_words(service: &AutomationService, task: &AutomationTask, wall: Wall, locale: Locale) -> (Status, String) {
    let said = |zh: &str, en: &str| String::from(if locale == Locale::ZhCn { zh } else { en });
    let last = service.history(&task.id).pop();
    if let Some(run) = last.filter(|run| !run.phase.is_terminal()) {
        let since = wall.now.epoch_millis().saturating_sub(run.started_at.epoch_millis());
        return (Status::Running, format!("{} · {}", said("运行中", "Running"), clock_text(since)));
    }
    if !task.enabled {
        return (Status::Idle, said("已暂停", "Paused"));
    }
    if let Some(run) = last_failure(service, task) {
        let day = utc_label(wall.local(run.started_at), false);
        let day = day.split(' ').next().unwrap_or_default();
        return (Status::Error, format!("{} · {day}", said("上次失败", "Last run failed")));
    }
    let status = match last.map(|run| &run.phase) {
        Some(RunPhase::Succeeded { .. }) => Status::Success,
        Some(RunPhase::Cancelled) => Status::Cancelled,
        _ => Status::Pending,
    };
    let next = task.next_due.or_else(|| task.schedule.next_after(wall.now, task.anchor));
    (status, next.map_or_else(|| String::from("—"), |next| next_label(next, wall, locale)))
}

/// `02:14`, or `1:02:14` from an hour on.
fn clock_text(millis: i64) -> String {
    let seconds = millis.max(0) / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes:02}:{seconds:02}") }
}

/// The days of the week, from Sunday.
const WEEKDAYS: [(&str, &str); 7] =
    [("日", "Sun"), ("一", "Mon"), ("二", "Tue"), ("三", "Wed"), ("四", "Thu"), ("五", "Fri"), ("六", "Sat")];

/// `今天 18:00`, `明天 09:00`, `周五 18:00` within a week or `12 月 28 日 09:00`: when `at` is on `wall`.
fn next_label(at: UtcTimestamp, wall: Wall, locale: Locale) -> String {
    let day_of = |at: UtcTimestamp| wall.local(at).epoch_millis().div_euclid(86_400_000);
    let written = utc_label(wall.local(at), false);
    let (date, time) = written.split_once(' ').unwrap_or_default();
    // 1970-01-01 was a Thursday.
    let weekday = usize::try_from((day_of(at) + 4).rem_euclid(7)).unwrap_or_default();
    let (weekday, english) = WEEKDAYS.get(weekday).copied().unwrap_or_default();
    match (day_of(at) - day_of(wall.now), locale) {
        (0, Locale::ZhCn) => format!("今天 {time}"),
        (0, Locale::EnUs) => format!("Today {time}"),
        (1, Locale::ZhCn) => format!("明天 {time}"),
        (1, Locale::EnUs) => format!("Tomorrow {time}"),
        (2..7, Locale::ZhCn) => format!("周{weekday} {time}"),
        (2..7, Locale::EnUs) => format!("{english} {time}"),
        (_, Locale::ZhCn) => {
            let (month, day) = date.split_once('-').unwrap_or_default();
            format!("{} 月 {} 日 {time}", month.trim_start_matches('0'), day.trim_start_matches('0'))
        }
        (_, Locale::EnUs) => format!("{date} {time}"),
    }
}

fn cloud_view(linked: &LinkedCloudJob, followed: impl Fn(&CloudJobId) -> bool) -> CloudJobRowView {
    let badge = match linked.state {
        CloudJobState::Queued => RunBadge::Pending,
        CloudJobState::Running | CloudJobState::Blocked | CloudJobState::Cancelling => RunBadge::Running,
        CloudJobState::Completed => RunBadge::Succeeded,
        CloudJobState::Failed => RunBadge::Failed,
        CloudJobState::Cancelled => RunBadge::Cancelled,
    };
    let known = linked.state.is_terminal() || followed(&linked.job);
    CloudJobRowView {
        job: linked.job.clone(),
        steps: linked.steps.map(|steps| (steps.completed, steps.total)),
        badge: known.then_some(badge),
    }
}

fn run_view(run: &RunRecord, locale: Locale) -> RunView {
    let badge = match &run.phase {
        RunPhase::WaitsForEngine | RunPhase::PendingStage | RunPhase::Staged => RunBadge::Pending,
        RunPhase::Running { .. } => RunBadge::Running,
        RunPhase::Succeeded { .. } => RunBadge::Succeeded,
        RunPhase::Cancelled => RunBadge::Cancelled,
        RunPhase::Failed { reason: RunFailureReason::BlockedByModeration } => RunBadge::BlockedByModeration,
        RunPhase::Failed { .. } => RunBadge::Failed,
    };
    let note = match &run.phase {
        RunPhase::Failed { reason: RunFailureReason::UnsandboxedRefused } => Some(unsandboxed_note(locale)),
        RunPhase::WaitsForEngine => Some(waiting_note(locale)),
        RunPhase::Cancelled => None,
        _ => run.waited_for_engine.then(|| waited_note(locale)),
    };
    RunView { run_id: run.run_id.clone(), badge, note: note.map(str::to_owned) }
}

/// Why a run that is due has not begun.
const fn waiting_note(locale: Locale) -> &'static str {
    match locale {
        Locale::ZhCn => "你收回了一个文件夹权限，正在进行的任务结束后，这次运行会按新的权限开始。",
        Locale::EnUs => {
            "You took back access to a folder. This run starts with the new permissions once the work in progress \
             has ended."
        }
    }
}

/// Why a run began later than it was due.
const fn waited_note(locale: Locale) -> &'static str {
    match locale {
        Locale::ZhCn => "这次运行比计划时间晚开始：你收回了一个文件夹权限，它等到能按新的权限运行时才开始。",
        Locale::EnUs => {
            "This run started later than planned: you had taken back access to a folder, and it waited until it \
             could run with the new permissions."
        }
    }
}

/// Why a run without a sandbox did not start, and what to do about it.
const fn unsandboxed_note(locale: Locale) -> &'static str {
    match locale {
        Locale::ZhCn => "自动化任务不能以无沙盒方式运行，这次没有执行。请删除后重新创建这个任务，它会按自动档运行。",
        Locale::EnUs => {
            "Automations can’t run without a sandbox, so this run didn’t start. Remove this task and create it \
             again to run it in the automatic tier."
        }
    }
}

/// `MM-DD HH:MM` of `at`, in UTC (civil-from-days on the proleptic Gregorian calendar).
fn utc_label(at: codepuppy_contracts::primitives::UtcTimestamp, with_year: bool) -> String {
    let millis = at.epoch_millis();
    let days = millis.div_euclid(86_400_000);
    let of_day = millis.rem_euclid(86_400_000) / 60_000;
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let (hour, minute) = (of_day / 60, of_day % 60);
    if with_year {
        format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
    } else {
        format!("{month:02}-{day:02} {hour:02}:{minute:02}")
    }
}

/// `MM-DD HH:MM` of the run's slot, in UTC, and when it began if it had to wait first.
fn when(run: &RunRecord, locale: Locale) -> String {
    let slot = utc_label(run.slot, false);
    if !run.waited_for_engine || matches!(run.phase, RunPhase::WaitsForEngine | RunPhase::Cancelled) {
        return slot;
    }
    let began = utc_label(run.started_at, false);
    match locale {
        Locale::ZhCn => format!("{slot} · 等新权限生效，{began} 开始"),
        Locale::EnUs => format!("{slot} · waited for new permissions, started {began}"),
    }
}

fn utc_offset(minutes: i16) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.unsigned_abs();
    if minutes.is_multiple_of(60) {
        format!("UTC{sign}{}", minutes / 60)
    } else {
        format!("UTC{sign}{}:{:02}", minutes / 60, minutes % 60)
    }
}

/// An interval in the largest unit it is a whole number of.
fn interval_label(every_minutes: u32, chinese: bool) -> String {
    let units = [(7 * 24 * 60, "周", "week"), (24 * 60, "天", "day"), (60, "小时", "hour"), (1, "分钟", "min")];
    let whole = units.into_iter().find(|(minutes, ..)| every_minutes.is_multiple_of(*minutes));
    let (minutes, zh, en) = whole.unwrap_or((1, "分钟", "min"));
    match (every_minutes / minutes, chinese) {
        (1, true) => format!("每{zh}"),
        (count, true) => format!("每 {count} {zh}"),
        (1, false) => format!("Every {en}"),
        (count, false) if minutes == 1 => format!("Every {count} {en}"),
        (count, false) => format!("Every {count} {en}s"),
    }
}

fn schedule_label(schedule: &ScheduleSpec, locale: Locale) -> String {
    let chinese = locale == Locale::ZhCn;
    match *schedule {
        ScheduleSpec::Interval { every_minutes } => interval_label(every_minutes, chinese),
        ScheduleSpec::DailyAt { hour, minute, tz_offset_minutes } => {
            let zone = utc_offset(tz_offset_minutes);
            if chinese {
                format!("每天 {hour:02}:{minute:02}（{zone}）")
            } else {
                format!("Daily at {hour:02}:{minute:02} ({zone})")
            }
        }
        ScheduleSpec::Weekly { hour, minute, tz_offset_minutes, .. } => {
            let zone = utc_offset(tz_offset_minutes);
            if chinese {
                format!("每周 {hour:02}:{minute:02}（{zone}）")
            } else {
                format!("Weekly at {hour:02}:{minute:02} ({zone})")
            }
        }
        ScheduleSpec::OnceAt { at } => utc_label(at, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When an automation is next and how long one runs, on the clock of the user.
    #[test]
    fn what_is_next_is_said_by_the_day_and_a_run_by_its_minutes() {
        const HOUR: i64 = 3_600_000;
        // Friday, 2026-12-18, 23:30 in Shanghai: the day after begins there half an hour later.
        let now = UtcTimestamp::from_epoch_millis(1_797_607_800_000);
        let wall = Wall { now, offset_minutes: 480 };
        let next = |hours: i64, locale| {
            next_label(UtcTimestamp::from_epoch_millis(now.epoch_millis() + hours * HOUR), wall, locale)
        };
        let said = |locale| [0, 1, 48, 24 * 6, 24 * 7, 24 * 20].map(|hours| next(hours, locale));
        assert_eq!(
            said(Locale::ZhCn),
            ["今天 23:30", "明天 00:30", "周日 23:30", "周四 23:30", "12 月 25 日 23:30", "1 月 7 日 23:30"]
        );
        assert_eq!(
            said(Locale::EnUs),
            ["Today 23:30", "Tomorrow 00:30", "Sun 23:30", "Thu 23:30", "12-25 23:30", "01-07 23:30"]
        );
        assert_eq!([-5, 134_000, HOUR + 134_000].map(clock_text), ["00:00", "02:14", "1:02:14"]);
    }
}
