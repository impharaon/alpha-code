//! One run by itself: a window opens it, what the run left is read from its chat, and the same run is asked for again
//! where nobody knows yet how it ended.

use codepuppy_automation::{RunRead, RunRecord};
use codepuppy_contracts::entities::AutomationRunId;

use super::*;
use crate::shell::SystemAsk;

impl AutomationScope {
    fn known_run(&self, run: &AutomationRunId) -> Result<&RunRecord, HostError> {
        let known = self.view.service().and_then(|service| service.run(run));
        known.ok_or_else(|| AutomationError::Domain(codepuppy_automation::DomainError::UnknownRun).into())
    }
}

impl Own<'_, AutomationScope> {
    pub(in crate::application) fn close_run(&mut self, window: WindowId) {
        self.on_page(window, |part| part.sheet = None);
    }

    /// Changes what `window` shows of `run`, while it still looks at that one.
    fn on_sheet(&mut self, window: WindowId, run: &AutomationRunId, change: impl FnOnce(&mut RunSheet)) {
        if let Some(sheet) = self.window(window).and_then(|part| part.sheet.as_mut()).filter(|sheet| sheet.run() == run)
        {
            change(sheet);
            self.redraw(window);
        }
    }
}

impl HostCore {
    /// Shows `run` in `window`. Joins the automations with the chat of the run in the engine.
    pub(super) fn open_run(&mut self, window: WindowId, run: AutomationRunId) -> Result<(), HostError> {
        self.automation.known_run(&run)?;
        self.own::<AutomationScope>().on_page(window, |part| part.sheet = Some(RunSheet::new(run)));
        self.read_run(window)
    }

    /// Reads what the run `window` looks at left, once it is over and as long as that was not asked for. Joins the
    /// automations with the engine and the files of the workspace.
    pub(super) fn read_run(&mut self, window: WindowId) -> Result<(), HostError> {
        let sheet = self.windows.get(&window).and_then(|state| state.parts.automation().sheet());
        let known = sheet.and_then(|sheet| Some((sheet, self.automation.known_run(sheet.run()).ok()?)));
        let Some((run, (session, prompt, folder))) = known.and_then(|(sheet, run)| {
            let (session, prompt, folder) = sheet.to_read(run)?;
            Some((run.run_id.clone(), (session.clone(), prompt.clone(), folder.cloned())))
        }) else {
            return Ok(());
        };
        let Some(engine) = self.server.engine().cloned() else {
            self.own::<AutomationScope>().on_sheet(window, &run, |sheet| sheet.has_read(None));
            return Ok(());
        };
        let demand = EngineAsk::AtWork(ActivationPolicy::OnDemand, ActivationReason::UserAction).demand(&engine);
        let (asked, named) = (Arc::clone(&engine), self.workspace.files_of_a_run());
        let read = move || {
            let Some(left) = engine.run_left(&session, &prompt)? else { return Some(RunRead::Gone) };
            let files = folder.map(|folder| named(&folder, left.writes));
            Some(RunRead::Is { said: left.said, files, unread: left.unread })
        };
        let (of, lost) = (run.clone(), run.clone());
        let settled = move |own: &mut Own<'_, AutomationScope>, _: &mut Effects, read: Option<RunRead>| {
            own.on_sheet(window, &of, |sheet| sheet.has_read(read));
            None
        };
        let step = Box::new(move || demand.map(|demand| EngineStep::ask(asked, demand)));
        let job = AutomationScope::read_step(window, step, Box::new(read), Box::new(settled));
        let job = job.the_latest("automation.run").if_lost(move |own, _, _| {
            own.on_sheet(window, &lost, |sheet| sheet.has_read(None));
        });
        self.submit(job)?;
        self.own::<AutomationScope>().on_sheet(window, &run, RunSheet::reads);
        Ok(())
    }

    /// Reads again what could not be read. Joins the same as [`Self::read_run`].
    pub(super) fn read_run_again(&mut self, window: WindowId, run: &AutomationRunId) -> Result<(), HostError> {
        self.own::<AutomationScope>().on_sheet(window, run, RunSheet::read_again);
        self.read_run(window)
    }

    /// Runs the automation `id` once more. A run `window` looks at stays what it is. Joins the automations with the
    /// engine a run needs.
    pub(super) fn run_again(&mut self, window: WindowId, id: AutomationId) -> Result<(), HostError> {
        let newest = self.automation.view().service().and_then(|service| service.newest_run(&id)).cloned();
        self.run_automation(window, id)?;
        self.own::<AutomationScope>().on_page(window, |part| {
            part.sheet.iter_mut().for_each(|sheet| sheet.asked_for_another(newest.clone()));
        });
        Ok(())
    }

    /// Asks once more for `run`. It is the same run whatever comes of that. Joins the automations with the engine that
    /// is asked.
    pub(super) fn look_at_run(&mut self, window: WindowId, run: AutomationRunId) -> Result<(), HostError> {
        let look =
            AutomationJob::pressed(window, Press::Look(run.clone()), |host, ids, clock| host.look_up(ids, clock));
        let settled: Settled = Box::new(move |own, _, result| {
            own.on_sheet(window, &run, RunSheet::looked_at);
            // That nobody answered is what the page says then.
            failure_of(result.or_else(|error| match error {
                AutomationError::EngineOffline => Ok(()),
                error => Err(error),
            }))
        });
        let ask = EngineAsk::AtWork(ActivationPolicy::OnDemand, ActivationReason::UserAction);
        self.automation_engine_job(AutomationJob { settled, ..look }, ask)
    }

    /// Shows a file that `run` made. Joins the automations with the preview of the workspace.
    pub(super) fn open_run_file(
        &mut self,
        window: WindowId,
        run: &AutomationRunId,
        path: String,
    ) -> Result<(), HostError> {
        if let Some(project) = self.automation.known_run(run)?.project.clone() {
            self.show_file_of(window, project, path);
        }
        Ok(())
    }

    /// Copies the facts of the run `window` looks at. Joins its page, which names models and folders, with the system.
    pub(super) fn copy_run(&mut self, window: WindowId, run: &AutomationRunId) {
        let Some(state) = self.windows.get(&window) else { return };
        let props = self.automation_props(state, &self.settings.shared_snapshot());
        let feature_automation::PageView::Task(task) = &props.page else { return };
        let Some(shown) = task.run.as_ref().filter(|shown| shown.run == *run) else { return };
        let text = automation_binding::copied(shown, &task.name, state.summary.locale);
        self.windows.ask_system(window, SystemAsk::Copy { text, is_chat: false });
        self.own::<AutomationScope>().on_sheet(window, run, RunSheet::copied);
    }
}
