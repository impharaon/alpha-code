//! Automations page binding: projects the automation ledger the host last copied into the
//! automations page. Runs, their staging and their reconciliation belong to the automation host;
//! this binding only labels what it reads.

use codepuppy_automation::{CloudJobState, LinkedCloudJob, RunFailureReason, RunPhase, RunRecord, ScheduleSpec};
use codepuppy_contracts::entities::{AutomationId, CloudJobId};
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
    let listed = selected.filter(|id| automations.iter().any(|row| row.id == **id));
    let chosen = listed.or_else(|| automations.first().map(|row| &row.id)).cloned();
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
