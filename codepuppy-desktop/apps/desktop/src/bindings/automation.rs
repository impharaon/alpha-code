//! Automations page binding: projects the automation ledger the host last copied into the
//! automations page. Runs, their staging and their reconciliation belong to the automation host;
//! this binding only labels what it reads.

use codepuppy_automation::{
    CloudJobState, CronDays, EndedRun, LinkedCloudJob, LocalTime, LocalZone, RunFailureReason, RunPhase, RunRecord,
    ScheduleSpec,
};
use codepuppy_contracts::entities::{AutomationId, CloudJobId};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_platform::system::notifications::{Notice, NotificationTarget};
use codepuppy_ui::Locale;
use feature_automation::{
    AutomationRowView, ChangedTaskView, CloudJobRowView, NewTaskView, RunBadge, RunHistoryRowView, RunView, ViewProps,
};

use crate::application::automation_host::{AutomationView, NEW_SCHEDULES, NewAutomation, TaskDraft};

/// The automations page, with `selected` chosen, `new` about to be made and `change` not saved yet.
/// `followed` says whether the end of a cloud job that has not ended can still arrive.
pub fn props(
    view: &AutomationView,
    selected: Option<&AutomationId>,
    (new, change): (NewAutomation, Option<TaskDraft>),
    followed: impl Fn(&CloudJobId) -> bool,
    (now, locale): (UtcTimestamp, Locale),
) -> ViewProps {
    let Some(service) = view.service() else {
        return ViewProps {
            automations: Vec::new(),
            paused: false,
            selected: None,
            history: Vec::new(),
            cloud_jobs: Vec::new(),
            new_task: None,
            changed_task: None,
        };
    };
    let (snapshot, zone) = (service.snapshot(), view.zone());
    let automations: Vec<AutomationRowView> = snapshot
        .tasks
        .iter()
        .map(|task| AutomationRowView {
            id: task.id.clone(),
            name: task.name.clone(),
            enabled: task.enabled,
            schedule: schedule_label(&task.schedule, zone, locale),
            next_run: task.next_due.map(|due| next_label(due, now, zone, locale)),
            last_run: service.history(&task.id).last().map(|run| run_view(run, locale)),
        })
        .collect();
    let listed = selected.filter(|id| automations.iter().any(|row| row.id == **id));
    let chosen = listed.or_else(|| automations.first().map(|row| &row.id)).cloned();
    let runs = chosen.as_ref().map(|id| service.history(id)).unwrap_or_default();
    let cloud_jobs = runs.last().map_or(&[][..], |run| &run.cloud_jobs);
    let cloud_jobs = cloud_jobs.iter().rev().map(|linked| cloud_view(linked, &followed)).collect();
    let history = runs
        .iter()
        .rev()
        .map(|run| RunHistoryRowView { run: run_view(run, locale), label: past_label(run.slot, now, zone, locale) });
    let history = history.collect();
    let new_task = NewTaskView {
        typed: new.typed,
        message: new.message,
        schedules: NEW_SCHEDULES.iter().map(|schedule| schedule_label(schedule, zone, locale)).collect(),
        schedule: new.schedule,
    };
    let changed_task = change.map(|change| ChangedTaskView {
        id: change.id,
        name: change.name,
        instructions: change.prompt,
        field: change.field,
        schedules: change.schedules.iter().map(|schedule| schedule_label(schedule, zone, locale)).collect(),
        schedule: change.schedule,
    });
    ViewProps {
        automations,
        paused: snapshot.paused,
        selected: chosen,
        history,
        cloud_jobs,
        new_task: Some(new_task),
        changed_task,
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
        RunPhase::PendingStage | RunPhase::Staged => RunBadge::Pending,
        RunPhase::Running { .. } => RunBadge::Running,
        RunPhase::Succeeded { .. } => RunBadge::Succeeded,
        RunPhase::Cancelled => RunBadge::Cancelled,
        RunPhase::Failed { reason: RunFailureReason::BlockedByModeration } => RunBadge::BlockedByModeration,
        RunPhase::Failed { .. } => RunBadge::Failed,
    };
    let refused = run.phase == RunPhase::Failed { reason: RunFailureReason::UnsandboxedRefused };
    RunView { run_id: run.run_id.clone(), badge, note: refused.then(|| unsandboxed_note(locale).to_owned()) }
}

/// What the user hears of a run that ended.
pub fn notice(EndedRun { run, name, .. }: &EndedRun, locale: Locale) -> Notice {
    let target = NotificationTarget::Run { automation: run.automation.clone(), run: run.run_id.clone() };
    Notice {
        id: run.run_id.as_str().to_owned(),
        title: format!("⏱ {name}"),
        body: result_label(run, locale).unwrap_or_default(),
        group: Some(run.automation.as_str().to_owned()),
        sound: true,
        target,
    }
}

/// What became of a run that ended, in words: what it answered, or why it did not.
fn result_label(run: &RunRecord, locale: Locale) -> Option<String> {
    let said = |zh: &str, en: &str| Some(String::from(if locale == Locale::ZhCn { zh } else { en }));
    match &run.phase {
        RunPhase::PendingStage | RunPhase::Staged | RunPhase::Running { .. } => None,
        RunPhase::Succeeded { .. } => run.summary.clone().or_else(|| said("已完成", "Done")),
        RunPhase::Cancelled => said("你停止了这次运行", "You stopped this run"),
        RunPhase::Failed { reason } => match reason {
            RunFailureReason::TooLong => said("超过了单次最长运行时间", "It took longer than one run may"),
            RunFailureReason::BlockedByModeration => said("内容未通过安全审核", "The content was blocked"),
            RunFailureReason::UnsandboxedRefused => Some(unsandboxed_note(locale).to_owned()),
            RunFailureReason::EngineRefused
            | RunFailureReason::NotAdmitted
            | RunFailureReason::TurnFailed
            | RunFailureReason::Interrupted => said("没能完成", "It could not be completed"),
        },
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

/// `今天 09:00`, `昨天 09:00` or `12-20 09:00`: when `at` was on the clock on the wall.
fn past_label(at: UtcTimestamp, now: UtcTimestamp, zone: &LocalZone, locale: Locale) -> String {
    let (then, today) = (zone.local(at), zone.local(now));
    let LocalTime { month, day, hour, minute, .. } = then;
    match (today.day_number() - then.day_number(), locale) {
        (0, Locale::ZhCn) => format!("今天 {hour:02}:{minute:02}"),
        (0, Locale::EnUs) => format!("Today {hour:02}:{minute:02}"),
        (1, Locale::ZhCn) => format!("昨天 {hour:02}:{minute:02}"),
        (1, Locale::EnUs) => format!("Yesterday {hour:02}:{minute:02}"),
        _ => format!("{month:02}-{day:02} {hour:02}:{minute:02}"),
    }
}

/// `今天 18:00`, `明天 09:00` or `12 月 28 日 09:00`: when `at` will be on the clock on the wall.
fn next_label(at: UtcTimestamp, now: UtcTimestamp, zone: &LocalZone, locale: Locale) -> String {
    let (then, today) = (zone.local(at), zone.local(now));
    let LocalTime { month, day, hour, minute, .. } = then;
    match (then.day_number() - today.day_number(), locale) {
        (0, Locale::ZhCn) => format!("今天 {hour:02}:{minute:02}"),
        (0, Locale::EnUs) => format!("Today {hour:02}:{minute:02}"),
        (1, Locale::ZhCn) => format!("明天 {hour:02}:{minute:02}"),
        (1, Locale::EnUs) => format!("Tomorrow {hour:02}:{minute:02}"),
        (_, Locale::ZhCn) => format!("{month} 月 {day} 日 {hour:02}:{minute:02}"),
        (_, Locale::EnUs) => format!("{month}/{day} {hour:02}:{minute:02}"),
    }
}

/// The days of the week, from Sunday.
const WEEKDAYS: [(&str, &str); 7] =
    [("日", "Sun"), ("一", "Mon"), ("二", "Tue"), ("三", "Wed"), ("四", "Thu"), ("五", "Fri"), ("六", "Sat")];

/// The days a cron expression comes on, in words; `None` for days that have none.
fn days_label(days: &CronDays, chinese: bool) -> Option<String> {
    let said = |zh: &str, en: &str| Some(if chinese { zh.to_owned() } else { en.to_owned() });
    match days {
        CronDays::Every => said("每天", "Every day"),
        CronDays::OfMonth(day) if chinese => Some(format!("每月 {day} 日")),
        CronDays::OfMonth(day) => Some(format!("Every month on day {day}")),
        CronDays::Weekdays(days) => match days[..] {
            [1, 2, 3, 4, 5] => said("工作日", "Weekdays"),
            [0, 6] => said("周末", "Weekends"),
            _ => {
                let names = days.iter().filter_map(|day| WEEKDAYS.get(usize::from(*day)));
                let names: Vec<_> = names.map(|(zh, en)| if chinese { *zh } else { *en }).collect();
                Some(if chinese { format!("每周{}", names.join("/")) } else { format!("Every {}", names.join("/")) })
            }
        },
        CronDays::Other => None,
    }
}

/// A schedule in words. One that has none is `自定义时间`: nobody has to read cron.
fn schedule_label(schedule: &ScheduleSpec, zone: &LocalZone, locale: Locale) -> String {
    let chinese = locale == Locale::ZhCn;
    match schedule {
        ScheduleSpec::Interval { every_minutes } if every_minutes % 60 == 0 => match (every_minutes / 60, chinese) {
            (hours, true) => format!("每 {hours} 小时"),
            (1, false) => String::from("Every hour"),
            (hours, false) => format!("Every {hours} hours"),
        },
        ScheduleSpec::Interval { every_minutes } if chinese => format!("每 {every_minutes} 分钟"),
        ScheduleSpec::Interval { every_minutes } => format!("Every {every_minutes} min"),
        ScheduleSpec::Cron { expr } => {
            let words = days_label(&expr.days(), chinese).zip(expr.time());
            words.map_or_else(
                || String::from(if chinese { "自定义时间" } else { "Custom" }),
                |(days, (hour, minute))| format!("{days} {hour:02}:{minute:02}"),
            )
        }
        ScheduleSpec::OnceAt { at } => {
            let LocalTime { month, day, hour, minute, .. } = zone.local(*at);
            let once = if chinese { "一次性" } else { "Once" };
            format!("{once} · {month}/{day} {hour:02}:{minute:02}")
        }
    }
}
