//! Automations page binding: the automation domain over this data root's tasks-and-runs ledger and
//! the engine side of a run.
//!
//! A run is recorded before it is staged; the stage is a `queue` prompt that is only steered once
//! the ledger says it is staged, so a lost receipt is reconciled on the next start by a read-only
//! probe and the slot fires exactly once. A run's report opens read-only in the preview pane.

use std::sync::Arc;

use codepuppy_automation::{
    AutomationContext, AutomationEnginePort, AutomationService, AutomationStoragePort, AutomationTask, BeginOutcome,
    DomainError, EngineRefusal, RecoveredRun, RunPhase, RunRecord, ScheduleSpec, Snapshot, StageRequest, StagedProbe,
    TurnOutcome,
};
use codepuppy_contracts::entities::{AutomationId, AutomationRunId, PreviewResourceRef, StagedPromptRef};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use codepuppy_ui::Locale;
use feature_automation::{AutomationRowView, RunBadge, RunHistoryRowView, RunView, ViewProps};

/// Why an automation action did not take effect.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AutomationError {
    #[error("no engine is connected, so nothing can run")]
    EngineOffline,
    #[error("the automation ledger is unreadable; it was left untouched")]
    LedgerUnreadable(DomainError),
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// Stands in for the engine while none is connected: nothing reaches it, and a probe says so.
struct NoEngine;

impl AutomationEnginePort for NoEngine {
    fn stage(&self, _: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport })
    }

    fn steer(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport })
    }

    fn cancel(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        Err(MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::Transport })
    }

    fn probe(&self, _: &StagedPromptRef) -> StagedProbe {
        StagedProbe::Unreachable { cause: AmbiguousCause::Transport }
    }
}

/// The automation domain of one data root.
pub struct AutomationHost {
    service: Result<AutomationService, DomainError>,
    storage: Box<dyn AutomationStoragePort>,
    engine: Option<Arc<dyn AutomationEnginePort>>,
    recovered: Vec<RecoveredRun>,
}

/// A copy of the automation state for reading: pages and snapshots read it while a change may be
/// running on the host's background worker, so drawing never waits for the ledger.
#[derive(Clone, Debug)]
pub struct AutomationView {
    service: Result<AutomationService, DomainError>,
    recovered: Vec<RecoveredRun>,
}

impl AutomationHost {
    /// Reads the ledger and, with an engine connected, reconciles every unfinished run read-only.
    /// An unreadable ledger is reported and never replaced.
    pub fn open(
        storage: Box<dyn AutomationStoragePort>,
        engine: Option<Arc<dyn AutomationEnginePort>>,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Self {
        let service = AutomationService::load(storage.as_ref());
        let mut host = Self { service, storage, engine, recovered: Vec::new() };
        if let (Ok(service), Some(engine)) = (host.service.as_mut(), host.engine.as_ref()) {
            let ctx = AutomationContext { engine: engine.as_ref(), storage: host.storage.as_ref(), ids, clock };
            host.recovered = service.recover_on_startup(&ctx);
        }
        host
    }

    /// Reads the ledger again after the data root was emptied: whatever it holds now is the state,
    /// and nothing is written.
    pub fn reload(&mut self) {
        self.service = AutomationService::load(self.storage.as_ref());
        self.recovered.clear();
    }

    /// A copy of the current state for readers.
    pub fn view(&self) -> AutomationView {
        AutomationView { service: self.service.clone(), recovered: self.recovered.clone() }
    }

    /// Unfinished runs the start reconciled, with what each became.
    pub fn recovered(&self) -> &[RecoveredRun] {
        &self.recovered
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        self.service.as_ref().ok().map(AutomationService::snapshot)
    }

    pub fn run(&self, run: &AutomationRunId) -> Option<RunRecord> {
        self.service.as_ref().ok().and_then(|service| service.run(run).cloned())
    }

    fn with<T>(
        &mut self,
        needs_engine: bool,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
        act: impl FnOnce(&mut AutomationService, &AutomationContext<'_>) -> Result<T, DomainError>,
    ) -> Result<T, AutomationError> {
        let service = self.service.as_mut().map_err(|error| AutomationError::LedgerUnreadable(error.clone()))?;
        let engine: &dyn AutomationEnginePort = match &self.engine {
            Some(engine) => engine.as_ref(),
            None if needs_engine => return Err(AutomationError::EngineOffline),
            None => &NoEngine,
        };
        let ctx = AutomationContext { engine, storage: self.storage.as_ref(), ids, clock };
        Ok(act(service, &ctx)?)
    }

    pub fn upsert(
        &mut self,
        task: AutomationTask,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.upsert_task(task, ctx))
    }

    pub fn set_enabled(
        &mut self,
        id: &AutomationId,
        enabled: bool,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<(), AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.set_enabled(id, enabled, ctx).map(|_| ()))
    }

    pub fn run_now(
        &mut self,
        id: &AutomationId,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<BeginOutcome, AutomationError> {
        self.with(true, ids, clock, |service, ctx| service.run_now(id, ctx))
    }

    /// Starts every due slot; the scheduler's poll calls it.
    pub fn tick(&mut self, ids: &dyn IdMintPort, clock: &dyn ClockPort) -> Result<usize, AutomationError> {
        self.with(true, ids, clock, |service, ctx| service.tick(ctx).map(|report| report.started.len()))
    }

    pub fn advance(
        &mut self,
        run: &AutomationRunId,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<RunPhase, AutomationError> {
        self.with(true, ids, clock, |service, ctx| service.advance(run, ctx))
    }

    pub fn settle(
        &mut self,
        run: &AutomationRunId,
        outcome: TurnOutcome,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<RunPhase, AutomationError> {
        self.with(false, ids, clock, |service, ctx| service.settle(run, outcome, ctx))
    }

    pub fn cancel(
        &mut self,
        run: &AutomationRunId,
        ids: &dyn IdMintPort,
        clock: &dyn ClockPort,
    ) -> Result<RunPhase, AutomationError> {
        self.with(true, ids, clock, |service, ctx| service.cancel(run, ctx))
    }

    /// The report of a finished run, to open read-only; reopening never runs anything again.
    pub fn open_report(&self, run: &AutomationRunId) -> Result<PreviewResourceRef, AutomationError> {
        self.view().open_report(run)
    }

    /// The automations page, with `selected` chosen.
    pub fn props(&self, selected: Option<&AutomationId>, locale: Locale) -> ViewProps {
        self.view().props(selected, locale)
    }
}

impl AutomationView {
    /// Unfinished runs the start reconciled, with what each became.
    pub fn recovered(&self) -> &[RecoveredRun] {
        &self.recovered
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        self.service.as_ref().ok().map(AutomationService::snapshot)
    }

    /// The report of a finished run, to open read-only; reopening never runs anything again.
    pub fn open_report(&self, run: &AutomationRunId) -> Result<PreviewResourceRef, AutomationError> {
        let service = self.service.as_ref().map_err(|error| AutomationError::LedgerUnreadable(error.clone()))?;
        Ok(service.open_report(run)?.clone())
    }

    /// The automations page, with `selected` chosen.
    pub fn props(&self, selected: Option<&AutomationId>, locale: Locale) -> ViewProps {
        let Ok(service) = &self.service else {
            return ViewProps { automations: Vec::new(), selected: None, history: Vec::new() };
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
        let history = chosen
            .as_ref()
            .map(|id| {
                service
                    .history(id)
                    .into_iter()
                    .map(|run| RunHistoryRowView { run: run_view(run), label: slot_label(run) })
                    .collect()
            })
            .unwrap_or_default();
        ViewProps { automations, selected: chosen, history }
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
