//! The automation host: the automation domain over this data root's tasks-and-runs ledger and the
//! engine side of a run. The automations page binding only projects the copy it hands out.
//!
//! A run is recorded before it is staged; the stage is a `queue` prompt that is only steered once
//! the ledger says it is staged, so a lost receipt is reconciled on the next start by a read-only
//! probe and the slot fires exactly once. A run's report opens read-only in the preview pane.

use std::sync::Arc;

use codepuppy_automation::{
    AutomationContext, AutomationEnginePort, AutomationService, AutomationStoragePort, AutomationTask, BeginOutcome,
    DomainError, EngineRefusal, RecoveredRun, RunPhase, RunRecord, Snapshot, StageRequest, StagedProbe, TurnOutcome,
};
use codepuppy_contracts::entities::{AutomationId, AutomationRunId, PreviewResourceRef, StagedPromptRef};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};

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

    /// The ledger the view copied, or `None` while it is unreadable.
    pub fn service(&self) -> Option<&AutomationService> {
        self.service.as_ref().ok()
    }
}
