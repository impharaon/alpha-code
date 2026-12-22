//! Automation use cases: page presses go to the background lane; programmatic runs off the frame.

use super::*;

impl HostCore {
    pub(super) fn automations(&self) -> MutexGuard<'_, AutomationHost> {
        self.automation.host.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs an automation change on the UI thread after the worker finished, and publishes it.
    pub(super) fn automation_inline<T>(
        &mut self,
        act: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<T, AutomationError>,
    ) -> Result<T, AutomationError> {
        self.finish_jobs();
        let (ids, clock) = (Arc::clone(&self.ids), Arc::clone(&self.clock));
        let (result, view) = {
            let mut host = self.automations();
            let result = act(&mut host, ids.as_ref(), clock.as_ref());
            (result, host.view())
        };
        self.automation.view = view;
        self.generation += 1;
        result
    }

    /// Queues an automation change of `window`'s press on the background lane; a lane that cannot
    /// take it refuses the press by name.
    pub(super) fn automation_job(
        &mut self,
        window: WindowId,
        act: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<(), AutomationError>
        + Send
        + 'static,
    ) -> Result<(), HostError> {
        let host = Arc::clone(&self.automation.host);
        let (ids, clock) = (Arc::clone(&self.ids), Arc::clone(&self.clock));
        self.submit_job(Some(window), move || {
            let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
            let result = act(&mut host, ids.as_ref(), clock.as_ref());
            HostOutcome::Automation { result, view: host.view() }
        })?;
        Ok(())
    }

    pub(super) fn automation_props(&self, state: &WindowState) -> feature_automation::ViewProps {
        automation_binding::props(&self.automation.view, state.automation.as_ref(), state.summary.locale)
    }
}

impl DesktopHost {
    /// A press on the automations page.
    pub fn automation_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            feature_automation::intent_action(&core.automation_props(state), intent)
        };
        match action {
            Some(action) => self.automation_action(window, action),
            None => Ok(()),
        }
    }

    /// Forwards an automations page action to the automation domain. A change is written to the
    /// run ledger on the background worker, so the press never waits for the disk; its failure
    /// shows on the page. A run's report opens read-only in the window's preview pane; reopening
    /// it never runs anything again.
    pub fn automation_action(&self, window: WindowId, action: AutomationAction) -> Result<(), HostError> {
        let report = {
            let mut guard = self.core.borrow_mut();
            let core = &mut *guard;
            let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
            state.job_error = None;
            core.generation += 1;
            match action {
                AutomationAction::Select(id) => {
                    state.automation = Some(id);
                    return Ok(());
                }
                AutomationAction::SetEnabled { id, enabled } => {
                    core.automation_job(window, move |host, ids, clock| host.set_enabled(&id, enabled, ids, clock))?;
                    return Ok(());
                }
                AutomationAction::RunNow(id) => {
                    core.automation_job(window, move |host, ids, clock| host.run_now(&id, ids, clock).map(|_| ()))?;
                    return Ok(());
                }
                AutomationAction::CancelRun(run) => {
                    core.automation_job(window, move |host, ids, clock| host.cancel(&run, ids, clock).map(|_| ()))?;
                    return Ok(());
                }
                AutomationAction::OpenRunReport(run) => core.automation.view.open_report(&run)?,
            }
        };
        self.open_preview(window, report)
    }

    /// Adds or replaces an automation.
    pub fn upsert_automation(&self, task: codepuppy_automation::AutomationTask) -> Result<(), HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.upsert(task, ids, clock))?)
    }

    /// Starts every due automation slot.
    pub fn tick_automations(&self) -> Result<usize, HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.tick(ids, clock))?)
    }

    /// Moves a run forward: a staged prompt is steered once the ledger says it is staged.
    pub fn advance_automation(&self, run: &AutomationRunId) -> Result<codepuppy_automation::RunPhase, HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.advance(run, ids, clock))?)
    }

    /// The engine reported how a run's turn ended.
    pub fn settle_automation(
        &self,
        run: &AutomationRunId,
        outcome: codepuppy_automation::TurnOutcome,
    ) -> Result<codepuppy_automation::RunPhase, HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.settle(run, outcome, ids, clock))?)
    }

    pub fn automation_snapshot(&self) -> Option<codepuppy_automation::Snapshot> {
        self.core.borrow().automation.view.snapshot()
    }

    /// Unfinished runs the start reconciled.
    pub fn automation_recovered(&self) -> Vec<codepuppy_automation::RecoveredRun> {
        self.core.borrow().automation.view.recovered().to_vec()
    }
}
