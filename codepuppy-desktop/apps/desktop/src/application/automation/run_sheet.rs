//! One run by itself: a window opens it, what the run left is read from its chat, and the same run is asked for again
//! where nobody knows yet how it ended.

use codepuppy_automation::RunRecord;
use codepuppy_contracts::entities::AutomationRunId;

use super::*;
use crate::shell::SystemAsk;

/// The run a window looks at.
#[derive(Clone, Debug)]
pub(crate) struct RunSheet {
    pub(crate) run: AutomationRunId,
    pub(crate) left: RunRead,
    /// The user had it looked at again.
    pub(crate) is_looked_at: bool,
    /// The newest run of the automation as another one was asked for from here.
    pub(crate) begun_after: Option<AutomationRunId>,
    pub(crate) is_copied: bool,
}

/// How far what a run left is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RunRead {
    /// To be read as soon as the run is over.
    Unasked,
    Reading,
    Failed,
    /// Its prompt is not in the chat any more.
    Gone,
    Is {
        said: String,
        /// `None` for one that worked in no project.
        files: Option<Vec<String>>,
        unread: usize,
    },
}

impl Own<'_, AutomationScope> {
    /// Changes what `window` shows of `run`, while it still looks at that one.
    fn on_sheet(&mut self, window: WindowId, run: &AutomationRunId, change: impl FnOnce(&mut RunSheet)) {
        if let Some(sheet) = self.window(window).and_then(|part| part.sheet.as_mut()).filter(|sheet| sheet.run == *run)
        {
            change(sheet);
            self.redraw(window);
        }
    }
}

impl HostCore {
    fn known_run(&self, run: &AutomationRunId) -> Result<&RunRecord, HostError> {
        let known = self.automations().service().and_then(|service| service.run(run));
        known.ok_or_else(|| AutomationError::Domain(codepuppy_automation::DomainError::UnknownRun).into())
    }

    pub(super) fn open_run(&mut self, window: WindowId, run: AutomationRunId) -> Result<(), HostError> {
        self.known_run(&run)?;
        let left = RunRead::Unasked;
        let sheet = RunSheet { run, left, is_looked_at: false, begun_after: None, is_copied: false };
        self.own::<AutomationScope>().on_page(window, |part| part.sheet = Some(sheet));
        self.read_run(window)
    }

    pub(in crate::application) fn close_run(&mut self, window: WindowId) {
        self.own::<AutomationScope>().on_page(window, |part| part.sheet = None);
    }

    /// Reads what the run `window` looks at left, once it is over and as long as that was not asked for.
    pub(super) fn read_run(&mut self, window: WindowId) -> Result<(), HostError> {
        let sheet = self.windows.get(&window).and_then(|state| state.parts.automation().sheet());
        let Some(run) = sheet.filter(|sheet| sheet.left == RunRead::Unasked).map(|sheet| sheet.run.clone()) else {
            return Ok(());
        };
        let left = self.known_run(&run).ok().and_then(RunRecord::left_in);
        let Some((session, prompt, folder)) = left.map(|(at, by, folder)| (at.clone(), by.clone(), folder.cloned()))
        else {
            return Ok(());
        };
        let Some(engine) = self.server.engine().cloned() else {
            self.own::<AutomationScope>().on_sheet(window, &run, |sheet| sheet.left = RunRead::Failed);
            return Ok(());
        };
        let demand = EngineAsk::AtWork(ActivationPolicy::OnDemand, ActivationReason::UserAction).demand(&engine);
        let (asked, named) = (Arc::clone(&engine), self.files_of_a_run());
        let read = move || {
            let Some(left) = engine.run_left(&session, &prompt)? else { return Some(RunRead::Gone) };
            let files = folder.map(|folder| named(&folder, left.writes));
            Some(RunRead::Is { said: left.said, files, unread: left.unread })
        };
        let (of, lost) = (run.clone(), run.clone());
        let settled = move |own: &mut Own<'_, AutomationScope>, _: &mut Effects, read: Option<RunRead>| {
            own.on_sheet(window, &of, |sheet| sheet.left = read.unwrap_or(RunRead::Failed));
            None
        };
        let step = Box::new(move || demand.map(|demand| EngineStep::ask(asked, demand)));
        let job = AutomationScope::read_step(window, step, Box::new(read), Box::new(settled));
        let job = job.the_latest("automation.run").if_lost(move |own, _, _| {
            own.on_sheet(window, &lost, |sheet| sheet.left = RunRead::Failed);
        });
        self.submit(job)?;
        self.own::<AutomationScope>().on_sheet(window, &run, |sheet| sheet.left = RunRead::Reading);
        Ok(())
    }

    /// Reads again what could not be read.
    pub(super) fn read_run_again(&mut self, window: WindowId, run: &AutomationRunId) -> Result<(), HostError> {
        self.own::<AutomationScope>().on_sheet(window, run, |sheet| sheet.left = RunRead::Unasked);
        self.read_run(window)
    }

    /// Runs the automation `id` once more. A run `window` looks at stays what it is.
    pub(super) fn run_again(&mut self, window: WindowId, id: AutomationId) -> Result<(), HostError> {
        let newest = self.automations().service().and_then(|service| service.newest_run(&id)).cloned();
        self.run_automation(window, id)?;
        self.own::<AutomationScope>().on_page(window, |part| {
            part.sheet.iter_mut().for_each(|sheet| sheet.begun_after.clone_from(&newest));
        });
        Ok(())
    }

    /// Asks once more for `run`. It is the same run whatever comes of that.
    pub(super) fn look_at_run(&mut self, window: WindowId, run: AutomationRunId) -> Result<(), HostError> {
        let look =
            AutomationJob::pressed(window, Press::Look(run.clone()), |host, ids, clock| host.look_up(ids, clock));
        let settled: Settled = Box::new(move |own, _, result| {
            own.on_sheet(window, &run, |sheet| sheet.is_looked_at = true);
            // That nobody answered is what the page says then.
            failure_of(result.or_else(|error| match error {
                AutomationError::EngineOffline => Ok(()),
                error => Err(error),
            }))
        });
        let ask = EngineAsk::AtWork(ActivationPolicy::OnDemand, ActivationReason::UserAction);
        self.automation_engine_job(AutomationJob { settled, ..look }, ask)
    }

    pub(super) fn open_run_file(
        &mut self,
        window: WindowId,
        run: &AutomationRunId,
        path: String,
    ) -> Result<(), HostError> {
        if let Some(project) = self.known_run(run)?.project.clone() {
            self.show_file_of(window, project, path);
        }
        Ok(())
    }

    /// Copies the facts of the run `window` looks at.
    pub(super) fn copy_run(&mut self, window: WindowId, run: &AutomationRunId) {
        let Some(state) = self.windows.get(&window) else { return };
        let props = self.automation_props(state, &self.settings.shared_snapshot());
        let feature_automation::PageView::Task(task) = &props.page else { return };
        let Some(shown) = task.run.as_ref().filter(|shown| shown.run == *run) else { return };
        let text = automation_binding::copied(shown, &task.name, state.summary.locale);
        self.windows.ask_system(window, SystemAsk::Copy { text, is_chat: false });
        self.own::<AutomationScope>().on_sheet(window, run, |sheet| sheet.is_copied = true);
    }
}
