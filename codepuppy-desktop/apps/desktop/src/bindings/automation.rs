//! Automations page binding: projects the automation ledger the host last copied into the
//! automations page. Runs, their staging and their reconciliation belong to the automation host;
//! this binding only labels what it reads.

use codepuppy_automation::{CloudJobState, LinkedCloudJob, RunPhase, RunRecord, ScheduleSpec};
use codepuppy_contracts::entities::{AutomationId, CloudJobId};
use codepuppy_ui::Locale;
use feature_automation::{AutomationRowView, CloudJobRowView, RunBadge, RunHistoryRowView, RunView, ViewProps};

use crate::application::automation_host::AutomationView;

/// The automations page, with `selected` chosen. `followed` says whether the end of a cloud job that
/// has not ended can still arrive.
pub fn props(
    view: &AutomationView,
    selected: Option<&AutomationId>,
    followed: impl Fn(&CloudJobId) -> bool,
    locale: Locale,
) -> ViewProps {
    let Some(service) = view.service() else {
        return ViewProps { automations: Vec::new(), selected: None, history: Vec::new(), cloud_jobs: Vec::new() };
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
            last_run: service.history(&task.id).last().map(|run| run_view(run)),
        })
        .collect();
    let chosen = selected.cloned().or_else(|| automations.first().map(|row| row.id.clone()));
    let runs = chosen.as_ref().map(|id| service.history(id)).unwrap_or_default();
    let cloud_jobs = runs.last().map_or(&[][..], |run| &run.cloud_jobs);
    let cloud_jobs = cloud_jobs.iter().rev().map(|linked| cloud_view(linked, &followed)).collect();
    let history =
        runs.iter().rev().map(|run| RunHistoryRowView { run: run_view(run), label: slot_label(run) }).collect();
    ViewProps { automations, selected: chosen, history, cloud_jobs }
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

fn run_view(run: &RunRecord) -> RunView {
    let badge = match &run.phase {
        RunPhase::PendingStage | RunPhase::Staged => RunBadge::Pending,
        RunPhase::Running { .. } => RunBadge::Running,
        RunPhase::Succeeded { .. } => RunBadge::Succeeded,
        RunPhase::Cancelled => RunBadge::Cancelled,
        RunPhase::Failed { reason: codepuppy_automation::RunFailureReason::BlockedByModeration } => {
            RunBadge::BlockedByModeration
        }
        RunPhase::Failed { .. } => RunBadge::Failed,
    };
    RunView { run_id: run.run_id.clone(), badge }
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

/// `MM-DD HH:MM` of the run's slot, in UTC.
fn slot_label(run: &RunRecord) -> String {
    utc_label(run.slot, false)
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

fn schedule_label(schedule: &ScheduleSpec, locale: Locale) -> String {
    let chinese = locale == Locale::ZhCn;
    match *schedule {
        ScheduleSpec::Interval { every_minutes } => {
            if chinese {
                format!("每 {every_minutes} 分钟")
            } else {
                format!("Every {every_minutes} min")
            }
        }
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
