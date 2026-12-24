//! Automation use cases: page presses and the schedule go to the background lanes; programmatic runs
//! off the frame.
//!
//! What needs an engine takes two steps. The engine, which the conversations share, is waited for on the
//! engine lane, in short turns between the reads of that lane, so a slow start holds up no window, no
//! approval and no conversation. The run is recorded, staged and steered on the automation lane, in order
//! with every other ledger change. The application holds the engine, never a window: closing the
//! window a run was started from changes nothing.

use std::collections::BTreeSet;
use std::time::Duration;

use codepuppy_automation::{AutomationTask, CatchUpPolicy, LinkedCloudJob, OverlapPolicy, TaskEdit, TaskOptions};
use codepuppy_cloud::JobStatus;
use codepuppy_contracts::entities::{AutomationId, CloudJobId, EnginePurpose};
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use codepuppy_session::timeline::PartPayload;
use feature_automation::TaskField;

use self::automation_host::{NEW_SCHEDULES, NewAutomation, ScheduleNeed, TaskDraft};
use self::automation_wakes::ScheduledWakes;
use self::cloud::CloudDesk;
use self::sidecar_answers::linked;
use super::use_cases::HostEffect;
use super::*;
use crate::composition::engine::{EngineAnswer, EngineDemand, EngineHold, EnginePoll, StartingEngine};

/// Characters of its instructions a new automation is named after.
const NAME_CHARS: usize = 40;

/// How long one turn waits for an engine that starts, before the engine lane goes on.
const ENGINE_TURN: Duration = Duration::from_millis(100);

/// What a run asks the engine for.
#[derive(Clone, Copy)]
enum EngineAsk {
    /// A run starts: the engine has to call models the way the account does now.
    Start(ActivationPolicy, ActivationReason),
    /// A run it already has is looked up or stopped: the engine that runs will do.
    AtWork(ActivationPolicy, ActivationReason),
}

impl EngineAsk {
    /// What to ask `engine` for; `None` when it can be used as it is.
    fn demand(self, engine: &LazyEngine) -> Option<EngineDemand> {
        match self {
            Self::AtWork(..) if engine.is_running(EnginePurpose::Interactive) => None,
            Self::Start(policy, reason) | Self::AtWork(policy, reason) => {
                Some(EngineDemand::automation(policy, reason))
            }
        }
    }
}

/// A request for an engine that starts. It is withdrawn once nobody waits for it any more.
struct EngineWait {
    engine: Arc<LazyEngine>,
    starting: StartingEngine,
}

impl Drop for EngineWait {
    fn drop(&mut self) {
        self.engine.cancel(&self.starting);
    }
}

/// Where a request for the engine stands.
enum EngineStep {
    Held(EngineHold),
    Waiting(EngineWait),
    Offline,
}

impl EngineStep {
    fn ask(engine: Arc<LazyEngine>, demand: EngineDemand) -> Self {
        match engine.request(LeaseOwner::Application, demand) {
            Ok(EngineAnswer::Ready(held)) => Self::Held(EngineHold::new(engine, held)),
            Ok(EngineAnswer::Starting(starting)) => Self::wait(EngineWait { engine, starting }),
            Err(_) => Self::Offline,
        }
    }

    /// One turn of waiting. The request's own deadline ends the last one.
    fn wait(wait: EngineWait) -> Self {
        std::thread::sleep(ENGINE_TURN);
        match wait.engine.poll(&wait.starting) {
            EnginePoll::Starting => Self::Waiting(wait),
            EnginePoll::Ready(held) => Self::Held(EngineHold::new(Arc::clone(&wait.engine), held)),
            EnginePoll::Failed(_) => Self::Offline,
        }
    }
}

type Change =
    Box<dyn FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<(), AutomationError> + Send>;
type Settled = Box<
    dyn FnOnce(&mut Own<'_, AutomationScope>, &mut Effects, Result<(), AutomationError>) -> Option<HostError> + Send,
>;

/// A change of the automations that is made in the background.
struct AutomationJob {
    window: Option<WindowId>,
    change: Change,
    /// Hears how the change went; a failure it returns shows in the window.
    settled: Settled,
}

impl AutomationJob {
    /// A press in `window`, which shows why it failed.
    fn pressed(
        window: WindowId,
        change: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<(), AutomationError>
        + Send
        + 'static,
    ) -> Self {
        let settled =
            |_: &mut Own<'_, AutomationScope>, _: &mut Effects, result: Result<(), AutomationError>| failure_of(result);
        Self { window: Some(window), change: Box::new(change), settled: Box::new(settled) }
    }

    /// Something nobody in particular asked for.
    fn unasked(
        change: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<(), AutomationError>
        + Send
        + 'static,
    ) -> Self {
        Self { window: None, change: Box::new(change), settled: Box::new(|_, _, _| None) }
    }
}

fn failure_of(result: Result<(), AutomationError>) -> Option<HostError> {
    result.err().map(HostError::from)
}

/// The report of a run that a window wants to see, and where it can be read.
struct ReportAsked {
    window: WindowId,
    engine: Arc<LazyEngine>,
    session: SessionId,
    report: PreviewResourceRef,
}

impl ReportAsked {
    /// The text of the report as the engine that ran it has it. The outer `None`: nobody answered.
    fn read(&self) -> Option<Option<String>> {
        let history = self.engine.run_history(&self.session)?;
        let PreviewResourceRef::RichBlock { message_id, part_id } = &self.report else { return Some(None) };
        let message = history.messages.into_iter().find(|message| message.id == *message_id);
        let part = message.and_then(|message| message.parts.into_iter().find(|part| part.id == *part_id));
        Some(match part.map(|part| part.payload) {
            Some(PartPayload::Text(part)) => Some(part.text),
            _ => None,
        })
    }
}

/// The automation domain; page presses change it on the background lane.
pub(super) struct AutomationScope {
    host: Arc<Mutex<AutomationHost>>,
    /// The automation state after its last change, for pages and readers.
    view: AutomationView,
    /// The reports of runs that were read from the engine, so opening one again asks it nothing.
    reports: Vec<(PreviewResourceRef, String)>,
    /// What starts the application when something is due while it is closed; `None` for one nobody starts.
    wakes: Option<ScheduledWakes>,
    /// What tells the user that a run ended; `None` where nothing does.
    notices: Option<Notices>,
    ids: Arc<dyn IdMintPort>,
    clock: Arc<dyn ClockPort>,
}

/// What a window keeps of the automations page.
#[derive(Default)]
pub(crate) struct AutomationWindow {
    /// The automation the window selected.
    selected: Option<AutomationId>,
    /// The run the window was asked to show before the automations were read.
    awaited_run: Option<AutomationRunId>,
    /// The instructions the window typed for an automation it has not made.
    instructions: String,
}

impl WindowPart for AutomationWindow {}

impl AutomationWindow {
    pub(crate) const fn selected(&self) -> Option<&AutomationId> {
        self.selected.as_ref()
    }

    pub(crate) const fn instructions(&self) -> &str {
        self.instructions.as_str()
    }
}

/// What the automations do for others, and for their own receipts.
pub(super) enum AutomationEffect {
    /// Record how far the cloud said these jobs are.
    JobsHeard(Vec<JobStatus>),
    /// Show the automations as the ledger has them: a change of them did not say how it ended.
    ReadBack,
    /// Show the report of a run in the window that asked for it.
    ShowReport { window: WindowId, report: PreviewResourceRef },
    /// Show what became of a run in a window that was asked for it.
    ShowRun { window: WindowId, run: AutomationRunId },
}

impl AutomationScope {
    pub(super) fn start(host: AutomationHost, ids: Arc<dyn IdMintPort>, clock: Arc<dyn ClockPort>) -> Self {
        let view = host.view();
        Self { host: Arc::new(Mutex::new(host)), view, reports: Vec::new(), wakes: None, notices: None, ids, clock }
    }

    /// What tells the user that a run ended.
    pub(super) const fn notices(&self) -> Option<&Notices> {
        self.notices.as_ref()
    }

    /// The host itself, for the threads that answer engines.
    pub(super) const fn shared(&self) -> &Arc<Mutex<AutomationHost>> {
        &self.host
    }

    /// The text of the report `resource`, when it was read from the engine.
    pub(super) fn report(&self, resource: &PreviewResourceRef) -> Option<&str> {
        self.reports.iter().find(|(report, _)| report == resource).map(|(_, text)| text.as_str())
    }

    fn lock(&self) -> MutexGuard<'_, AutomationHost> {
        self.host.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shows the automations as the ledger has them.
    fn read_back(&mut self) {
        let view = self.lock().view();
        self.view = view;
    }

    /// Follows `change` of the ledger right here.
    fn change<T>(
        &mut self,
        change: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<T, AutomationError>,
    ) -> Result<T, AutomationError> {
        let (ids, clock) = (Arc::clone(&self.ids), Arc::clone(&self.clock));
        let result = change(&mut self.lock(), ids.as_ref(), clock.as_ref());
        self.read_back();
        result
    }
}

impl Own<'_, AutomationScope> {
    /// The change `window` writes, with what its text field holds now.
    fn written_change(&mut self, window: WindowId) -> Option<TaskDraft> {
        let (automation, part) = self.both(window)?;
        automation.change_in(window, part)
    }

    /// Ends the change `window` writes and gives its text field back to the new automation.
    fn close_change(&mut self, window: WindowId) {
        let Some(change) = self.view.change(window) else { return };
        self.view.put_change(window, None);
        if let Some(part) = self.window(window) {
            part.instructions = change.set_aside;
        }
    }

    /// The text field of `window` goes over to `field` of the change it writes.
    fn write_field(&mut self, window: WindowId, field: TaskField) {
        let Some(mut change) = self.written_change(window) else { return };
        change.field = field;
        if let Some(part) = self.window(window) {
            part.instructions.clone_from(change.text());
        }
        self.view.put_change(window, Some(change));
    }

    /// Opens the automation `id` for changes in `window`. The page has one text field, so what was typed
    /// for a new automation is set aside meanwhile.
    fn start_change(&mut self, window: WindowId, id: &AutomationId) -> Result<(), HostError> {
        self.view.readable()?;
        let task = self.view.service().and_then(|service| service.task(id)).cloned();
        let task = task.ok_or(AutomationError::Domain(codepuppy_automation::DomainError::UnknownAutomation))?;
        let part = self.window(window).ok_or(HostError::UnknownWindow)?;
        let typed = std::mem::replace(&mut part.instructions, task.prompt.clone());
        self.view.start_change(window, &task, typed);
        Ok(())
    }
}

impl AutomationScope {
    /// `job` for the automation lane. `held` is given back once the change is made.
    fn job(&self, job: AutomationJob, held: Option<EngineHold>) -> Job<Self> {
        let AutomationJob { window, change, settled } = job;
        let host = Arc::clone(&self.host);
        let (ids, clock) = (Arc::clone(&self.ids), Arc::clone(&self.clock));
        let work = move || -> Settle<Self> {
            let (result, view) = {
                let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
                let result = change(&mut host, ids.as_ref(), clock.as_ref());
                (result, host.view())
            };
            drop(held);
            Box::new(move |own, standing, effects| {
                // Under a later fence the state is published by the look at the ledger queued behind this.
                if standing.is_current() {
                    own.view = view;
                }
                settled(own, effects, result)
            })
        };
        Job::on(LaneName::Automation, work)
            .asked_in(window)
            .if_lost(|_, _, effects| effects.look_again(AutomationEffect::ReadBack))
    }

    /// Takes `step` on the engine lane, and the next one as soon as it is known where that led. What
    /// was asked for under an earlier account ends with it, as a prompt does.
    fn engine_step(job: AutomationJob, step: Box<dyn FnOnce() -> EngineStep + Send>) -> Job<Self> {
        let window = job.window;
        let work = move || -> Settle<Self> {
            let step = step();
            Box::new(move |own, standing, effects| {
                if !standing.is_current() {
                    return None;
                }
                match step {
                    EngineStep::Held(held) => effects.go_on(own.job(job, Some(held))),
                    EngineStep::Waiting(wait) => {
                        effects.go_on(Self::engine_step(job, Box::new(|| EngineStep::wait(wait))));
                    }
                    EngineStep::Offline => return (job.settled)(own, effects, Err(AutomationError::EngineOffline)),
                }
                None
            })
        };
        Job::on(LaneName::Engine, work).asked_in(window).within(&[Scope::Account])
    }

    /// Takes `step` on the engine lane until the engine is there, then reads the report from it. A step
    /// without an answer needs no engine to be started. A window that closed waits for no report.
    fn report_step(asked: ReportAsked, step: Box<dyn FnOnce() -> Option<EngineStep> + Send>) -> Job<Self> {
        let window = asked.window;
        let work = move || -> Settle<Self> {
            let read = match step() {
                Some(EngineStep::Waiting(wait)) => {
                    return Box::new(move |_, standing, effects| {
                        if standing.is_current() {
                            effects.go_on(Self::report_step(asked, Box::new(|| Some(EngineStep::wait(wait)))));
                        }
                        None
                    });
                }
                Some(EngineStep::Offline) => None,
                // The engine is held until the report is read.
                held => {
                    let read = asked.read();
                    drop(held);
                    read
                }
            };
            Box::new(move |own, standing, effects| {
                let ReportAsked { window, report, .. } = asked;
                if !standing.is_current() {
                    return None;
                }
                let Some(text) = read else { return Some(AutomationError::EngineOffline.into()) };
                // Without its text the pane says that the report cannot be shown.
                own.reports.extend(text.map(|text| (report.clone(), text)));
                effects.raise(AutomationEffect::ShowReport { window, report });
                None
            })
        };
        let work = Job::on(LaneName::Engine, work).asked_in(window).within(&[Scope::Account, Scope::Window]);
        // The report asked for last is the one to show.
        work.the_latest("automation.report")
    }

    fn change_in(&self, window: WindowId, part: &AutomationWindow) -> Option<TaskDraft> {
        let mut change = self.view.change(window)?;
        change.text().clone_from(&part.instructions);
        Some(change)
    }
}

impl HostCore {
    pub(super) fn automation_effect(&mut self, effect: AutomationEffect) -> Result<(), HostError> {
        match effect {
            AutomationEffect::JobsHeard(heard) => self.cloud_jobs_heard(heard),
            AutomationEffect::ReadBack => self.automation.read_back(),
            AutomationEffect::ShowReport { window, report } => self.show_report(window, report)?,
            // One without a report is on the page as it ended.
            AutomationEffect::ShowRun { window, run } => {
                if self.automation.view.open_report(&run).is_ok() {
                    self.open_run_report(window, &run)?;
                }
            }
        }
        Ok(())
    }

    /// Reads the automations and reconciles unfinished runs read-only, on the automation lane.
    pub(super) fn open_stored_automations(&mut self) -> Result<(), TaskSubmitError> {
        let (host, ids) = (Arc::clone(&self.automation.host), Arc::clone(&self.automation.ids));
        let clock = Arc::clone(&self.automation.clock);
        let open = Job::on(LaneName::Automation, move || {
            let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
            host.restore(ids.as_ref(), clock.as_ref());
            let view = host.view();
            let settle: Settle<AutomationScope> = Box::new(move |own, standing, effects| {
                if standing.is_current() {
                    own.view = view;
                }
                for window in own.windows() {
                    if let Some(run) = own.window(window).and_then(|part| part.awaited_run.take()) {
                        effects.raise(AutomationEffect::ShowRun { window, run });
                    }
                }
                None
            });
            settle
        });
        self.queue(open.if_lost(|_, _, effects| effects.look_again(AutomationEffect::ReadBack)))
    }

    /// [`Self::open_stored_automations`] on this thread. Off the frame only.
    pub(super) fn open_automations_here(&mut self) {
        self.automation.lock().restore(self.automation.ids.as_ref(), self.automation.clock.as_ref());
        self.read_automations_here();
    }

    /// Shows the automations as the ledger has them, read on this thread. Off the frame only.
    pub(super) fn read_automations_here(&mut self) {
        self.own::<AutomationScope>().read_back();
    }

    /// `window` was asked for the automation `id` and for what became of `run`, which waits until the
    /// automations are read.
    pub(super) fn show_automation(&mut self, window: WindowId, id: Option<AutomationId>, run: Option<AutomationRunId>) {
        self.select_automation(window, id);
        let Some(run) = run else { return };
        let is_known = self.automation.view.service().is_some_and(|service| service.run(&run).is_some());
        if !is_known {
            if let Some(part) = self.own::<AutomationScope>().window(window) {
                part.awaited_run = Some(run);
            }
        } else if let Err(error) = self.automation_effect(AutomationEffect::ShowRun { window, run }) {
            self.windows.tell(window, error);
        }
    }

    /// The automation selected in `window`; `None` leaves the selection as it is.
    pub(super) fn select_automation(&mut self, window: WindowId, id: Option<AutomationId>) {
        if let (Some(id), Some(part)) = (id, self.own::<AutomationScope>().window(window)) {
            part.selected = Some(id);
        }
    }

    /// `window` typed `text` for an automation.
    pub(super) fn type_automation(&mut self, window: WindowId, text: String) {
        if let Some(part) = self.own::<AutomationScope>().window(window) {
            part.instructions = text;
        }
    }

    /// The automations as they are after their last change.
    pub(super) const fn automations(&self) -> &AutomationView {
        &self.automation.view
    }

    /// Whether an automation that is switched on has a schedule.
    pub(super) fn has_schedule(&self) -> bool {
        self.automation.lock().has_enabled_schedule()
    }

    /// The data root was emptied, and the ledger with it.
    pub(super) fn automations_cleared(&mut self, view: AutomationView) {
        self.automation.view = view;
        self.automation.reports.clear();
    }

    /// Runs an automation change on the UI thread after the worker finished, and publishes it.
    fn automation_inline<T>(
        &mut self,
        act: impl FnOnce(&mut AutomationHost, &dyn IdMintPort, &dyn ClockPort) -> Result<T, AutomationError>,
    ) -> Result<T, AutomationError> {
        self.finish_jobs();
        self.kernel.redraw();
        self.own::<AutomationScope>().change(act)
    }

    /// Queues an automation change on its lane; a lane that cannot take it refuses it by name.
    fn automation_job(&mut self, job: AutomationJob) -> Result<(), HostError> {
        let job = self.automation.job(job, None);
        Ok(self.submit(job)?)
    }

    /// Shows the automations as they are now, after every change queued before. `false` when the lane
    /// cannot take it.
    pub(super) fn reread_automations(&mut self) -> bool {
        self.automation_job(AutomationJob::unasked(|_, _, _| Ok(()))).is_ok()
    }

    /// [`Self::automation_job`] for a change that needs the engine. One that has to start is waited
    /// for first; when it does not, the change is never made and nothing is recorded.
    fn automation_engine_job(&mut self, job: AutomationJob, ask: EngineAsk) -> Result<(), HostError> {
        let asked = self.server.engine().cloned().and_then(|engine| ask.demand(&engine).map(|demand| (engine, demand)));
        match asked {
            Some((engine, demand)) => {
                let step = Box::new(move || EngineStep::ask(engine, demand));
                Ok(self.submit(AutomationScope::engine_step(job, step))?)
            }
            None => self.automation_job(job),
        }
    }

    /// Opens the report of `run` in `window`. It is a message of the run's session, which this host does
    /// not follow: the first time it is read from the engine, and that changes nothing.
    fn open_run_report(&mut self, window: WindowId, run: &AutomationRunId) -> Result<(), HostError> {
        let report = self.automation.view.open_report(run)?;
        let record = self.automation.view.service().and_then(|service| service.run(run));
        let session = record.map(|record| record.staged.session_id.clone());
        let in_a_message = matches!(report, PreviewResourceRef::RichBlock { .. });
        match (self.server.engine().cloned(), session) {
            (Some(engine), Some(session)) if in_a_message && self.message_text(&report).is_none() => {
                let demand =
                    EngineAsk::AtWork(ActivationPolicy::OnDemand, ActivationReason::UserAction).demand(&engine);
                let asked = ReportAsked { window, engine: Arc::clone(&engine), session, report };
                let step = Box::new(move || demand.map(|demand| EngineStep::ask(engine, demand)));
                Ok(self.submit(AutomationScope::report_step(asked, step))?)
            }
            _ => self.show_report(window, report),
        }
    }

    /// Opens `report` in the preview pane of `window` and goes to the page that has the pane. A window
    /// that went elsewhere while the report was read stays there.
    fn show_report(&mut self, window: WindowId, report: PreviewResourceRef) -> Result<(), HostError> {
        self.preview(codepuppy_preview::Command::Open { window, resource: report })?;
        if self.windows.get(&window).is_some_and(|state| state.summary.surface == Surface::Automations) {
            self.switch_surface(window, Surface::Workspace);
        }
        Ok(())
    }

    /// Makes an automation that does `instructions` on the schedule at `index` of those on offer, in the
    /// project `window` has open now: it goes on working there whatever is opened later. The instructions
    /// are what `window` typed for it, or the message of its chat, and are gone from there once they are on
    /// their way.
    fn create_automation(&mut self, window: WindowId, instructions: String, index: usize) -> Result<(), HostError> {
        let unknown = AutomationError::Domain(codepuppy_automation::DomainError::InvalidSchedule);
        let schedule = NEW_SCHEDULES.get(index).cloned().ok_or(unknown)?;
        // An unreadable ledger takes no further automation.
        self.automation.view.readable()?;
        let minted =
            self.kernel.ids.mint_request_id().and_then(|id| AutomationId::new(format!("auto_{}", id.as_str())));
        let id = minted.map_err(|_| HostError::RandomSource)?;
        let part = self.windows.get(&window).map(|state| state.parts.automation());
        let typed = part.is_some_and(|part| !part.instructions.trim().is_empty());
        let written_in = if typed { None } else { self.draft_key(window) };
        let task = AutomationTask {
            id: id.clone(),
            name: instructions.trim().lines().next().unwrap_or_default().chars().take(NAME_CHARS).collect(),
            prompt: instructions.clone(),
            enabled: true,
            schedule,
            overlap: OverlapPolicy::default(),
            catch_up: CatchUpPolicy::default(),
            anchor: self.kernel.clock.now_utc(),
            next_due: None,
            queued: None,
        };
        let options = TaskOptions::default();
        let project =
            self.windows.get(&window).and_then(|state| state.chat.as_ref()).map(|chat| chat.directory.clone());
        let draft = written_in.clone();
        let settled = move |own: &mut Own<'_, AutomationScope>, effects: &mut Effects, result| {
            // One that could not be written is part of the state all the same, and written with the next
            // change.
            let is_made = own.view.service().is_some_and(|service| service.task(&id).is_some());
            if let Some(part) = own.window(window) {
                if is_made {
                    part.selected = Some(id);
                } else if typed && part.instructions.is_empty() {
                    // What was not taken goes back to where it was written.
                    part.instructions.clone_from(&instructions);
                }
            }
            if let Some(key) = draft.filter(|_| !is_made) {
                effects.settle(ConversationEffect::GiveBack { key, text: instructions });
            }
            failure_of(result)
        };
        let change = move |host: &mut AutomationHost, ids: &dyn IdMintPort, clock: &dyn ClockPort| {
            host.create(task, project, options, ids, clock)
        };
        self.automation_job(AutomationJob {
            window: Some(window),
            change: Box::new(change),
            settled: Box::new(settled),
        })?;
        if typed && let Some(part) = self.own::<AutomationScope>().window(window) {
            part.instructions.clear();
        }
        if let Some(key) = written_in {
            self.write_draft(key, String::new())?;
        }
        Ok(())
    }

    /// The change `window` writes, with what its text field holds now.
    fn automation_change(&self, window: WindowId) -> Option<TaskDraft> {
        self.automation.change_in(window, self.windows.get(&window)?.parts.automation())
    }

    /// Saves the change of `id`, on the schedule at `index` of those on offer for it. The page goes on
    /// with it until it is written, and after a failure.
    fn update_automation(
        &mut self,
        window: WindowId,
        id: AutomationId,
        (name, prompt): (String, String),
        index: usize,
    ) -> Result<(), HostError> {
        let written = self.automation_change(window).filter(|change| change.id == id);
        let schedule = written.as_ref().and_then(|change| change.schedules.get(index)).cloned();
        let unknown = AutomationError::Domain(codepuppy_automation::DomainError::InvalidSchedule);
        let edit = TaskEdit {
            name: Some(name),
            prompt: Some(prompt),
            schedule: Some(schedule.ok_or(unknown)?),
            ..TaskEdit::default()
        };
        let change = move |host: &mut AutomationHost, ids: &dyn IdMintPort, clock: &dyn ClockPort| {
            host.update(&id, edit, ids, clock)
        };
        let settled =
            move |own: &mut Own<'_, AutomationScope>, _: &mut Effects, result: Result<(), AutomationError>| {
                // What was written since is not saved yet.
                if result.is_ok() && own.written_change(window) == written {
                    own.close_change(window);
                }
                failure_of(result)
            };
        self.automation_job(AutomationJob {
            window: Some(window),
            change: Box::new(change),
            settled: Box::new(settled),
        })
    }

    /// Removes the automation `id`. No window shows it or goes on changing it afterwards.
    fn delete_automation(&mut self, window: WindowId, id: AutomationId) -> Result<(), HostError> {
        let gone = id.clone();
        let change =
            move |host: &mut AutomationHost, ids: &dyn IdMintPort, clock: &dyn ClockPort| host.delete(&id, ids, clock);
        let settled =
            move |own: &mut Own<'_, AutomationScope>, _: &mut Effects, result: Result<(), AutomationError>| {
                if result.is_ok() {
                    for window in own.windows() {
                        if own.view.change(window).is_some_and(|change| change.id == gone) {
                            own.close_change(window);
                        }
                        if let Some(part) = own.window(window) {
                            part.selected.take_if(|shown| *shown == gone);
                        }
                    }
                }
                failure_of(result)
            };
        self.automation_job(AutomationJob {
            window: Some(window),
            change: Box::new(change),
            settled: Box::new(settled),
        })
    }

    /// What the automations have to do by themselves. While a clear removes what is stored it stays due.
    fn poll_automations(&mut self, woke: bool) -> bool {
        !self.data_clear.is_running()
            && (self.poll_schedule(woke)
                | self.follow_awaited_jobs()
                | self.tell_when_to_wake()
                | self.tell_of_ended_runs())
    }

    /// Tells the user of the runs that ended, as far as their tasks want that. Returns whether it handed
    /// anything over.
    pub(super) fn tell_of_ended_runs(&mut self) -> bool {
        let ended = self.automation.view.take_ended();
        let Some(notices) = self.automation.notices.clone() else { return false };
        let locale = self.kernel.locale;
        let told: Vec<_> =
            ended.iter().filter(|ended| ended.notify).map(|ended| automation_binding::notice(ended, locale)).collect();
        if told.is_empty() {
            return false;
        }
        let work = move || -> Settle<AutomationScope> {
            told.into_iter().for_each(|notice| notices.post(notice));
            Box::new(|_, _, _| None)
        };
        self.submit(Job::on(LaneName::Automation, work)).is_ok()
    }

    /// Tells the system when the application has to be there, when that changed. The jobs of the system are
    /// those of the one process of the data root.
    pub(super) fn tell_when_to_wake(&mut self) -> bool {
        let Some(wakes) = self.automation.wakes.clone().filter(|_| self.kernel.instance.is_some()) else {
            return false;
        };
        let Some(turn) = self.automation.view.take_wakes() else { return false };
        let work = move || -> Settle<AutomationScope> {
            turn.answered(wakes.register(&turn.plan));
            Box::new(|_, _, _| None)
        };
        self.submit(Job::on(LaneName::Automation, work)).is_ok()
    }

    /// Hands the next turn of the schedule to the background, when there is something to do.
    fn poll_schedule(&mut self, woke: bool) -> bool {
        // What is due is the business of the one process of the data root.
        let Some(owner) = self.root_ownership() else { return false };
        let Some((turn, need)) = self.automation.view.take_turn(self.kernel.clock.as_ref(), woke) else { return false };
        if need == ScheduleNeed::Zone {
            let mut look = AutomationJob::unasked(AutomationHost::read_zone);
            look.settled = Box::new(move |_, _, _| {
                drop(turn);
                None
            });
            return self.automation_job(look).is_ok();
        }
        if need != ScheduleNeed::Ledger && !self.start.account_known() {
            // An engine is not started signed out only because nobody looked who is signed in. What
            // is due stays due.
            return self.look_who_is_signed_in();
        }
        let awaited = self.automation.view.awaited_cloud_jobs().into_iter();
        let abandoned: BTreeSet<CloudJobId> = awaited.filter(|job| !self.cloud_job_followed(job)).collect();
        let change = move |host: &mut AutomationHost, ids: &dyn IdMintPort, clock: &dyn ClockPort| {
            host.run_schedule(&owner, &abandoned, ids, clock)
        };
        let settled = move |own: &mut Own<'_, AutomationScope>, effects: &mut Effects, result| {
            if let Err(error) = result {
                turn.failed(own.clock.monotonic());
                // Nobody pressed anything, so every window that shows the automations says why none runs.
                effects.settle(HostEffect::TellPage {
                    surface: Surface::Automations,
                    error: AutomationError::into(error),
                });
            }
            None
        };
        let job = AutomationJob { window: None, change: Box::new(change), settled: Box::new(settled) };
        let queued = match need {
            ScheduleNeed::Zone | ScheduleNeed::Ledger => self.automation_job(job),
            ScheduleNeed::LookUp => self
                .automation_engine_job(job, EngineAsk::AtWork(ActivationPolicy::OnEvent, ActivationReason::Recovery)),
            ScheduleNeed::Start => {
                let ask = EngineAsk::Start(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
                self.automation_engine_job(job, ask)
            }
        };
        queued.is_ok()
    }

    /// Queues the restore of the stored sign-in, which a start without a window leaves alone until
    /// something needs it. Returns whether it did.
    fn look_who_is_signed_in(&mut self) -> bool {
        self.start.account_is_due() && self.restore_account().is_ok()
    }

    /// Asks the cloud about the jobs unfinished runs wait for, away from the frame, so a run ends when
    /// its last job has, whether or not anybody looks. Returns whether it handed anything over.
    fn follow_awaited_jobs(&mut self) -> bool {
        let mut awaited = self.automation.view.awaited_cloud_jobs();
        awaited.retain(|job| self.cloud_job_followed(job));
        if awaited.is_empty() {
            return false;
        }
        if !self.start.account_known() {
            // The cloud knows the jobs by the account; its runs are read once that is known.
            return self.look_who_is_signed_in();
        }
        // Without the runs or a connection there is nobody to ask, and asking later costs nothing.
        let Ok(desk) = self.cloud_desk() else { return false };
        let Some(turn) = self.automation.view.take_cloud_turn(self.kernel.clock.as_ref()) else { return false };
        let ask = move |desk: &CloudDesk| {
            let (_, heard) = desk.follow_jobs(&awaited);
            drop(turn);
            heard
        };
        self.submit_cloud(None, desk, ask, |_: &mut Own<'_, AutomationScope>, effects, heard| {
            effects.look_again(AutomationEffect::JobsHeard(heard));
            None
        })
        .is_ok()
    }

    /// Records how far the cloud said these jobs are, for the runs that started them.
    fn cloud_jobs_heard(&mut self, heard: Vec<JobStatus>) {
        if heard.is_empty() {
            return;
        }
        // What could not be written stays part of the state and is written with the next change.
        let job = AutomationJob::unasked(move |host, ids, clock| {
            heard.iter().try_for_each(|status| host.record_cloud_progress(&linked(status), ids, clock))
        });
        self.automation_job(job).ok();
    }

    /// Whether an end of `job` can still arrive: the cloud domain tracks it for the current account,
    /// or has not read its runs yet.
    fn cloud_job_followed(&self, job: &CloudJobId) -> bool {
        let Some(jobs) = self.cloud.host().read() else { return true };
        jobs.runs().iter().any(|run| !run.is_frozen() && run.job() == Some(job))
    }

    pub(super) fn automation_props(&self, state: &WindowState) -> feature_automation::ViewProps {
        let followed = |job: &CloudJobId| self.cloud_job_followed(job);
        let view = &self.automation.view;
        let change = self.window_of(state).and_then(|window| self.automation_change(window));
        let new = self.new_automation(state);
        automation_binding::props(
            view,
            state.parts.automation().selected(),
            (new, change),
            followed,
            (self.kernel.clock.now_utc(), state.summary.locale),
        )
    }

    fn window_of(&self, state: &WindowState) -> Option<WindowId> {
        let is_shown = |window: &WindowId| self.windows.get(window).is_some_and(|held| std::ptr::eq(held, state));
        self.windows.ids().into_iter().find(is_shown)
    }

    /// The automation the window of `state` is about to make: what it typed for it or the message it
    /// writes, on the schedule it chose. A window without a chat writes no message.
    fn new_automation(&self, state: &WindowState) -> NewAutomation {
        let window = self.window_of(state);
        let draft = window.and_then(|window| self.draft_key(window));
        let message = draft.map_or("", |key| self.message_written(&key)).to_owned();
        let schedule = window.map_or(0, |window| self.automation.view.chosen_schedule(window));
        NewAutomation { typed: state.parts.automation().instructions.clone(), message, schedule }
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
    /// run ledger on the background worker, so the press never waits for the disk or the engine; its
    /// failure shows on the page. A run's report opens read-only in the window's preview pane;
    /// reopening it never runs anything again.
    pub fn automation_action(&self, window: WindowId, action: AutomationAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        core.kernel.redraw();
        match action {
            AutomationAction::Select(id) => {
                core.select_automation(window, Some(id));
                Ok(())
            }
            AutomationAction::SetPaused(paused) => core
                .automation_job(AutomationJob::pressed(window, move |host, ids, clock| {
                    host.set_paused(paused, ids, clock)
                })),
            AutomationAction::SetEnabled { id, enabled } => core
                .automation_job(AutomationJob::pressed(window, move |host, ids, clock| {
                    host.set_enabled(&id, enabled, ids, clock)
                })),
            AutomationAction::RunNow(id) => {
                // An unreadable ledger is no reason to start an engine.
                core.automation.view.readable()?;
                // Neither is a run that is refused anyway.
                let refused = core.automation.view.service().is_some_and(|service| service.refuses_to_run(&id));
                let job =
                    AutomationJob::pressed(window, move |host, ids, clock| host.run_now(&id, ids, clock).map(|_| ()));
                if refused {
                    return core.automation_job(job);
                }
                let ask = EngineAsk::Start(ActivationPolicy::OnDemand, ActivationReason::UserAction);
                core.automation_engine_job(job, ask)
            }
            AutomationAction::CancelRun(run) => {
                let job =
                    AutomationJob::pressed(window, move |host, ids, clock| host.cancel(&run, ids, clock).map(|_| ()));
                let ask = EngineAsk::AtWork(ActivationPolicy::OnDemand, ActivationReason::UserAction);
                core.automation_engine_job(job, ask)
            }
            AutomationAction::OpenRunReport(run) => core.open_run_report(window, &run),
            AutomationAction::WriteInstructions => {
                core.switch_surface(window, Surface::Conversation);
                Ok(())
            }
            AutomationAction::ChooseSchedule(index) => {
                core.own::<AutomationScope>().view.choose_schedule(window, index);
                Ok(())
            }
            AutomationAction::Create { instructions, schedule } => {
                core.create_automation(window, instructions, schedule)
            }
            AutomationAction::Change(id) => core.own::<AutomationScope>().start_change(window, &id),
            AutomationAction::WriteField(field) => {
                core.own::<AutomationScope>().write_field(window, field);
                Ok(())
            }
            AutomationAction::ChooseChangedSchedule(index) => {
                let mut own = core.own::<AutomationScope>();
                let change = own.written_change(window).map(|change| TaskDraft { schedule: index, ..change });
                own.view.put_change(window, change);
                Ok(())
            }
            AutomationAction::DiscardChange => {
                core.own::<AutomationScope>().close_change(window);
                Ok(())
            }
            AutomationAction::Update { id, name, instructions, schedule } => {
                core.update_automation(window, id, (name, instructions), schedule)
            }
            AutomationAction::Delete(id) => core.delete_automation(window, id),
        }
    }

    /// Adds or replaces an automation.
    pub fn upsert_automation(&self, task: codepuppy_automation::AutomationTask) -> Result<(), HostError> {
        Ok(self.core.borrow_mut().automation_inline(|host, ids, clock| host.upsert(task, ids, clock))?)
    }

    /// Runs the schedule: starts every due slot and looks up the runs that have not ended and the cloud
    /// jobs they wait for, in the background. It waits for nothing and needs no window, so whatever
    /// keeps the application going calls it next to [`Self::poll_background`], which takes in what
    /// became of it. However often it is called, a slot starts one run. Returns whether it handed
    /// anything to the background.
    pub fn poll_automation_schedule(&self) -> bool {
        self.core.borrow_mut().poll_automations(false)
    }

    /// Has the system start the application when something is due while it is closed.
    pub fn wake_by(&self, wakes: ScheduledWakes) {
        self.core.borrow_mut().automation.wakes = Some(wakes);
    }

    /// Has `notices` tell the user of the runs that end.
    pub fn notify_by(&self, notices: Notices) {
        self.core.borrow_mut().automation.notices = Some(notices);
    }

    /// The machine woke up: [`Self::poll_automation_schedule`], without the pause it otherwise makes
    /// between two looks at a run or after an engine that did not start.
    pub fn on_system_wake(&self) -> bool {
        self.core.borrow_mut().poll_automations(true)
    }

    /// The cloud reported `report` about a job that the engine session `session` started: accepted,
    /// how far it is, or how it ended. When that session is an automation run's, the run's page shows
    /// it and the run does not count as done before the job has ended. Any other session's job
    /// changes nothing here.
    pub fn automation_cloud_job(&self, session: &SessionId, report: LinkedCloudJob) -> Result<(), HostError> {
        let session = session.clone();
        // What could not be written stays part of the state and is written with the next change.
        let job = AutomationJob::unasked(move |host, ids, clock| host.record_cloud_job(&session, report, ids, clock));
        self.core.borrow_mut().automation_job(job)
    }

    /// Starts every due automation slot and waits for it, so never from a frame. A host that is not the one
    /// of its data root starts none.
    pub fn tick_automations(&self) -> Result<usize, HostError> {
        let mut core = self.core.borrow_mut();
        let Some(owner) = core.root_ownership() else { return Ok(0) };
        Ok(core.automation_inline(|host, ids, clock| host.tick(&owner, ids, clock))?)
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::{BTreeMap, VecDeque};
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};
    use std::time::Instant;

    use codepuppy_automation::{
        AutomationEnginePort, AutomationStoragePort, AutomationTask, CatchUpPolicy, CloudJobState, CloudJobSteps,
        EndedRun, EngineRefusal, LocalZone, OverlapPolicy, RunFailureReason, RunPhase, RunRecord, ScheduleSpec,
        StageRequest, StagedProbe, TurnOutcome,
    };
    use codepuppy_cloud::{
        CloudAnswer, CloudFailure, CloudRoute, CloudStoragePorts, CloudToolCall, CloudTransportPort,
        DirectCloudHttpRequest, FirstPartyCloudTool, ReconcileFinding,
    };
    use codepuppy_contracts::entities::{
        ApprovalRequestId, AutomationId, MessageId, PreviewResourceRef, ServerOwner, StagedPromptRef, TurnId,
        WorkspaceId,
    };
    use codepuppy_contracts::layout::{BuildChannel, CloudStateFile, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::models::EngineModelFacts;
    use codepuppy_contracts::ports::{ManualClock, MonotonicInstant, SequentialIdMint};
    use codepuppy_contracts::primitives::{AmbiguousCause, UtcTimestamp};
    use codepuppy_contracts::session::{
        ElicitationResolution, PromptAdmission, PromptDelivery, PromptSubmissionSnapshot,
    };
    use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
    use codepuppy_contracts::system::SystemFailure;
    use codepuppy_engine::sidecar_wire::UnattendedSession;
    use codepuppy_engine::{
        EngineApproval, EngineElicitation, EngineLiveNotification, EngineReadError, UnattendedDelivery,
    };
    use codepuppy_models::{CatalogError, EngineModelsSnapshot};
    use codepuppy_platform::system::notifications::{NotificationPermission, NotificationTarget};
    use codepuppy_platform::system::scheduled_wake::{WakeTime, WakeTimes};
    use codepuppy_session::timeline::{EventSeq, TimelineEvent};
    use codepuppy_session::{HistorySnapshot, PromptReconcilePort, PromptTransportPort, ReconcileOutcome};
    use codepuppy_ui::host::{Env, Ime, Key, KeyEvent, Mods, Runtime};

    use super::automation_host::{CLOUD_EVERY, FOLLOW_EVERY, RETRY_AFTER, ZONE_EVERY};
    use super::automation_wakes::tests::Jobs;
    use super::notices::tests::Center;
    use super::startup::GIVES_UP_AFTER;
    use super::*;
    use crate::HostEnvironment;
    use crate::composition::StartOrder;
    use crate::composition::engine::{
        DirectoryOpened, EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineLossWatcher, EngineRuntimePorts,
        EngineSite, EngineStart,
    };
    use crate::runtime::resource_registry::DataRootKey;
    use crate::runtime::{StartFailure, StopReport};

    const HOUR: u32 = 3_600_000;
    const PATIENCE: Duration = Duration::from_secs(10);

    // ── what lies outside the host ──────────────────────────────────────────────────────────

    #[derive(Clone, Debug)]
    enum Item {
        Waiting,
        Running,
        Finished(TurnOutcome),
    }

    /// Something that goes wrong between the host and the engine, once.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Loss {
        /// The prompt never arrives and neither does an answer.
        Stage,
        /// The prompt is taken in; the answer is lost.
        StageReceipt,
        /// The turn starts; the answer is lost.
        SteerReceipt,
        /// The engine ends once it has confirmed which runs nobody attends.
        EngineOnceTold,
        /// The engine ends before the turn starts.
        EngineAtSteer,
    }

    /// What the desktop's extension in the engine was told of the runs nobody attends.
    #[derive(Default)]
    struct Extension {
        /// What the engine that runs goes by; one that starts knows of nobody.
        known: Mutex<Vec<UnattendedSession>>,
        /// Every list it was handed, and whether it had to be confirmed.
        told: Mutex<Vec<(Vec<UnattendedSession>, bool)>>,
        /// What becomes of the next lists; the ones after them are confirmed.
        answers: Mutex<VecDeque<UnattendedDelivery>>,
    }

    impl Extension {
        fn known(&self) -> Vec<UnattendedSession> {
            self.known.lock().unwrap().clone()
        }

        fn told(&self) -> usize {
            self.told.lock().unwrap().len()
        }

        fn take(&self, sessions: Vec<UnattendedSession>, limit: Duration) -> UnattendedDelivery {
            self.told.lock().unwrap().push((sessions.clone(), !limit.is_zero()));
            let answer = self.answers.lock().unwrap().pop_front().unwrap_or(UnattendedDelivery::Acknowledged);
            if answer == UnattendedDelivery::Acknowledged {
                *self.known.lock().unwrap() = sessions;
            }
            answer
        }

        /// Whether it goes by `staged` as a prompt nobody attends.
        fn knows(&self, staged: &StagedPromptRef) -> bool {
            self.known().contains(&UnattendedSession {
                session_id: staged.session_id.as_str().to_owned(),
                agent: Some(String::from("build")),
                prompt_id: staged.message_id.as_str().to_owned(),
            })
        }
    }

    /// The inbox of the engine. It outlives the desktop, as the engine's own store does.
    #[derive(Default)]
    struct Inbox {
        extension: Extension,
        /// The generation of the engine that runs.
        running: AtomicU64,
        /// Prompts that were staged on an engine that did not know them as unattended.
        unannounced: AtomicUsize,
        /// Turns that started while the engine took them for attended: what they ask for would wait
        /// for a person until it runs out.
        attended: AtomicUsize,
        items: Mutex<BTreeMap<MessageId, Item>>,
        /// What it answers every run from now on.
        answer: Mutex<Option<String>>,
        /// What the runs were told to do, in the order they were staged.
        prompts: Mutex<Vec<String>>,
        /// The projects they were staged in.
        projects: Mutex<Vec<Option<CanonicalDirectory>>>,
        loss: Mutex<Option<Loss>>,
        /// Lookups still to go unanswered.
        unreachable: AtomicUsize,
        stages: AtomicUsize,
        steers: AtomicUsize,
        probes: AtomicUsize,
        /// Turns that started.
        executions: AtomicUsize,
        /// What the engine says by itself, and the requests it waits for an answer to.
        says: Mutex<VecDeque<EngineLiveNotification>>,
        asks: Mutex<Vec<EngineApproval>>,
        /// The subagents, each with the session it works for.
        works_for: Mutex<BTreeMap<SessionId, SessionId>>,
        /// The folders opened in the fence, and how many prompts were staged before each.
        opened: Mutex<Vec<(String, usize)>>,
        /// What becomes of the next of them; the ones after are open.
        fence: Mutex<VecDeque<DirectoryOpened>>,
        /// The questions that wait, each with the folder it is asked in, and those that were taken back.
        questions: Mutex<Vec<(CanonicalDirectory, EngineElicitation)>>,
        taken_back: Mutex<Vec<String>>,
    }

    impl Inbox {
        /// The tool call of `session` asks for `request`.
        fn ask(&self, host: &DesktopHost, session: &SessionId, request: &str) {
            let core = host.core.borrow();
            let asked = EngineApproval {
                request: ApprovalRequestId::new(request).unwrap(),
                session: session.clone(),
                fence: core.fence(),
                directory: Ok(core.workspace.snapshot().open[0].directory.clone()),
                action: String::from("bash"),
                resources: vec![String::from("git push")],
                source: None,
                metadata: serde_json::Value::Null,
                message: None,
            };
            self.asks.lock().unwrap().push(asked.clone());
            self.says.lock().unwrap().push_back(EngineLiveNotification::ApprovalAsked(asked));
        }

        /// The turn of `session` starts, as the event stream says it.
        fn starts_turn(&self, session: &SessionId) {
            let generation = EngineGeneration::new(self.running.load(Ordering::SeqCst));
            let event = TimelineEvent::ExecutionStarted { turn_id: None };
            self.says.lock().unwrap().push_back(EngineLiveNotification::SessionEvent {
                session: session.clone(),
                directory: Ok(CanonicalDirectory::new("/work/reports").unwrap()),
                event: LiveEvent { generation, seq: EventSeq::new(1), event },
            });
        }

        /// Loses what `loss` says, and with it the lookups that follow until the desktop is gone.
        fn lose(&self, loss: Loss) {
            *self.loss.lock().unwrap() = Some(loss);
        }

        /// Whether `loss` is what goes wrong next. It is over then.
        fn is_next(&self, loss: Loss) -> bool {
            self.loss.lock().unwrap().take_if(|next| *next == loss).is_some()
        }

        fn lost(&self, loss: Loss) -> bool {
            let lost = self.is_next(loss);
            if lost {
                self.unreachable.store(1, Ordering::SeqCst);
            }
            lost
        }

        fn say(&self, answer: &str) {
            *self.answer.lock().unwrap() = Some(answer.to_owned());
        }

        fn finish(&self, run: &RunRecord, outcome: TurnOutcome) {
            self.items.lock().unwrap().insert(run.staged.message_id.clone(), Item::Finished(outcome));
        }

        /// `(stages, steers, turns that started)` so far, none of which waits for a person.
        fn counts(&self) -> (usize, usize, usize) {
            let count = |counter: &AtomicUsize| counter.load(Ordering::SeqCst);
            assert_eq!(count(&self.attended), 0, "a turn started before the engine knew that nobody attends it");
            assert_eq!(
                count(&self.unannounced),
                0,
                "a prompt was staged before the engine knew that nobody attends it"
            );
            (count(&self.stages), count(&self.steers), count(&self.executions))
        }
    }

    fn unanswered() -> MutationFailure<EngineRefusal> {
        MutationFailure::Ambiguous { correlation_id: String::from("inbox"), cause: AmbiguousCause::Timeout }
    }

    impl AutomationEnginePort for Inbox {
        fn stage(&self, request: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
            self.stages.fetch_add(1, Ordering::SeqCst);
            assert_eq!((request.delivery, request.resume), (PromptDelivery::Queue, false), "staging starts nothing");
            if self.lost(Loss::Stage) {
                return Err(unanswered());
            }
            if !self.extension.knows(&request.staged) {
                self.unannounced.fetch_add(1, Ordering::SeqCst);
            }
            self.prompts.lock().unwrap().push(request.prompt.clone());
            self.projects.lock().unwrap().push(request.workspace_directory.clone());
            self.items.lock().unwrap().insert(request.staged.message_id.clone(), Item::Waiting);
            if self.lost(Loss::StageReceipt) { Err(unanswered()) } else { Ok(()) }
        }

        fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            self.steers.fetch_add(1, Ordering::SeqCst);
            let mut items = self.items.lock().unwrap();
            let item = items.get_mut(&staged.message_id).expect("only a staged prompt is steered");
            if matches!(item, Item::Waiting) {
                *item = Item::Running;
                self.executions.fetch_add(1, Ordering::SeqCst);
                if !self.extension.knows(staged) {
                    self.attended.fetch_add(1, Ordering::SeqCst);
                }
            }
            if self.lost(Loss::SteerReceipt) { Err(unanswered()) } else { Ok(()) }
        }

        fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            self.items.lock().unwrap().insert(staged.message_id.clone(), Item::Finished(TurnOutcome::Cancelled));
            Ok(())
        }

        fn probe(&self, staged: &StagedPromptRef) -> StagedProbe {
            self.probes.fetch_add(1, Ordering::SeqCst);
            if self.unreachable.load(Ordering::SeqCst) > 0 {
                return StagedProbe::Unreachable { cause: AmbiguousCause::Timeout };
            }
            let turn = TurnId::new(format!("turn_{}", staged.message_id.as_str())).unwrap();
            match self.items.lock().unwrap().get(&staged.message_id).cloned() {
                None => StagedProbe::Absent,
                Some(Item::Waiting) => StagedProbe::Pending { delivery: PromptDelivery::Queue },
                Some(Item::Running) => StagedProbe::Running { turn },
                Some(Item::Finished(outcome)) => StagedProbe::Finished { turn, outcome },
            }
        }
    }

    /// One engine. What it is asked reaches the inbox only while it is the one that runs.
    #[derive(Clone)]
    struct Running {
        inbox: Arc<Inbox>,
        generation: EngineGeneration,
        watcher: Arc<dyn EngineLossWatcher>,
    }

    impl Running {
        /// The inbox, unless this engine ended or ends now because of `loss`.
        fn inbox(&self, loss: Option<Loss>) -> Result<&Inbox, MutationFailure<EngineRefusal>> {
            if loss.is_some_and(|loss| self.inbox.is_next(loss)) {
                self.end();
            }
            let runs = self.inbox.running.load(Ordering::SeqCst) == self.generation.get();
            if runs { Ok(&self.inbox) } else { Err(unanswered()) }
        }

        /// It ends by itself.
        fn end(&self) {
            self.inbox.running.store(0, Ordering::SeqCst);
            self.watcher.engine_lost(self.generation);
        }
    }

    impl AutomationEnginePort for Running {
        fn stage(&self, request: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
            self.inbox(None)?.stage(request)
        }

        fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            self.inbox(Some(Loss::EngineAtSteer))?.steer(staged)
        }

        fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            self.inbox(None)?.cancel(staged)
        }

        fn probe(&self, staged: &StagedPromptRef) -> StagedProbe {
            let gone = StagedProbe::Unreachable { cause: AmbiguousCause::Transport };
            self.inbox(None).map_or(gone, |inbox| inbox.probe(staged))
        }

        fn report_text(&self, _: &StagedPromptRef, _: &PreviewResourceRef) -> Option<String> {
            self.inbox(None).ok()?.answer.lock().unwrap().clone()
        }
    }

    /// What the engine is to the conversations. A run touches none of it but the extension.
    struct Chat(Running);

    impl PromptTransportPort for Chat {
        fn submit(&self, _: &PromptSubmissionSnapshot) -> PromptAdmission {
            panic!("an automation sends no chat prompt")
        }
    }

    impl PromptReconcilePort for Chat {
        fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
            panic!("an automation looks up no chat prompt")
        }
    }

    impl EngineControlPort for Chat {
        fn control(&self, _: &EngineControl) -> Result<(), ControlFailure> {
            panic!("an automation controls no chat turn")
        }

        fn settle_elicitation(&self, reply: &codepuppy_session::ElicitationReply) -> Result<(), ControlFailure> {
            assert!(matches!(reply.resolution, ElicitationResolution::Cancelled { .. }), "nobody answers for a run");
            self.0.inbox.questions.lock().unwrap().retain(|(_, asked)| asked.prompt.id != reply.id);
            self.0.inbox.taken_back.lock().unwrap().push(reply.id.to_string());
            Ok(())
        }
    }

    impl ApprovalReplyPort for Chat {
        fn reply_once(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            panic!("an automation answers no approval")
        }

        fn reply_reject(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            panic!("an automation answers no approval")
        }
    }

    impl RegistrationSource for Chat {
        fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
            Ok(EngineModelsSnapshot { generation: self.0.generation, facts: EngineModelFacts::Ready(Vec::new()) })
        }
    }

    impl EngineLivePort for Chat {
        fn next_notification(&self) -> Option<EngineLiveNotification> {
            self.0.inbox.says.lock().unwrap().pop_front()
        }

        fn history(&self, _: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
            Err(EngineReadError::SessionNotFound)
        }

        fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
            let asks = self.0.inbox.asks.lock().unwrap();
            Ok(asks.iter().filter(|asked| &asked.session == session).cloned().collect())
        }

        fn lineage(&self, session: &SessionId, _: &CanonicalDirectory) -> Option<Vec<SessionId>> {
            let works_for = self.0.inbox.works_for.lock().unwrap();
            Some(std::iter::successors(Some(session.clone()), |session| works_for.get(session).cloned()).collect())
        }

        fn elicitations(&self, directory: &CanonicalDirectory) -> Result<Vec<EngineElicitation>, EngineReadError> {
            let questions = self.0.inbox.questions.lock().unwrap();
            Ok(questions.iter().filter(|(folder, _)| folder == directory).map(|(_, asked)| asked.clone()).collect())
        }

        fn open_directories(&self, directories: &[CanonicalDirectory], _: Duration) -> DirectoryOpened {
            let staged = self.0.inbox.stages.load(Ordering::SeqCst);
            let opened = directories.iter().map(|directory| (directory.as_str().to_owned(), staged));
            self.0.inbox.opened.lock().unwrap().extend(opened);
            self.0.inbox.fence.lock().unwrap().pop_front().unwrap_or(DirectoryOpened::Opened)
        }

        fn extension_active(&self) -> bool {
            true
        }

        fn publish_unattended(&self, sessions: Vec<UnattendedSession>, limit: Duration) -> UnattendedDelivery {
            let Ok(inbox) = self.0.inbox(None) else { return UnattendedDelivery::NotDelivered };
            let answer = inbox.extension.take(sessions, limit);
            if inbox.is_next(Loss::EngineOnceTold) {
                self.0.end();
            }
            answer
        }
    }

    /// What starts engines: every start says what it is for and waits while starts are held.
    #[derive(Default)]
    struct Engines {
        inbox: Arc<Inbox>,
        state: Mutex<EnginesState>,
        changed: Condvar,
    }

    #[derive(Default)]
    struct EnginesState {
        starts: Vec<EnginePurpose>,
        stops: usize,
        held: bool,
        fails: bool,
        /// No engine starts at all.
        offline: bool,
        /// The engine that started last.
        latest: Option<Running>,
        watcher: Option<Arc<dyn EngineLossWatcher>>,
    }

    impl Engines {
        /// The engine that runs ends by itself.
        fn crash(&self) {
            self.state.lock().unwrap().latest.as_ref().unwrap().end();
        }

        fn hold(&self, held: bool) {
            self.state.lock().unwrap().held = held;
            self.changed.notify_all();
        }

        /// The next start fails.
        fn fail_next(&self) {
            self.state.lock().unwrap().fails = true;
        }

        fn go_offline(&self, offline: bool) {
            self.state.lock().unwrap().offline = offline;
        }

        fn starts(&self) -> Vec<EnginePurpose> {
            self.state.lock().unwrap().starts.clone()
        }

        fn stops(&self) -> usize {
            self.state.lock().unwrap().stops
        }
    }

    impl EngineActivatorPort for Engines {
        fn engine_owner(&self) -> ServerOwner {
            ServerOwner::Managed
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            let mut state = self.state.lock().unwrap();
            state.starts.push(start.purpose);
            let instance = EngineInstanceId(state.starts.len() as u64);
            let (mut state, waited) = self.changed.wait_timeout_while(state, PATIENCE, |state| state.held).unwrap();
            assert!(!waited.timed_out(), "the test never let the engine start");
            if std::mem::take(&mut state.fails) || state.offline {
                return Err(StartFailure::clean("engine-exited"));
            }
            let watcher = state.watcher.clone().unwrap();
            let running = Running { inbox: self.inbox.clone(), generation: start.generation, watcher };
            state.latest = Some(running.clone());
            self.inbox.extension.known.lock().unwrap().clear();
            self.inbox.running.store(start.generation.get(), Ordering::SeqCst);
            let chat = Arc::new(Chat(running.clone()));
            Ok(EngineRuntimePorts {
                instance,
                generation: start.generation,
                prompts: chat.clone(),
                control: chat.clone(),
                approvals: chat.clone(),
                registration: chat.clone(),
                automation: Arc::new(running),
                live: chat,
            })
        }

        fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
            self.state.lock().unwrap().stops += 1;
            StopReport::Released
        }

        fn disconnect_engine(&self, _: EngineInstanceId) {}

        fn watch_losses(&self, watcher: Arc<dyn EngineLossWatcher>) {
            self.state.lock().unwrap().watcher = Some(watcher);
        }
    }

    /// The cloud: accepts every job under the next scripted name, and says how far each one is.
    #[derive(Default)]
    struct Cloud {
        names: Mutex<VecDeque<CloudJobId>>,
        /// `status` as the platform spells it; a job nobody moved is queued.
        phases: Mutex<BTreeMap<CloudJobId, &'static str>>,
        /// How often it was asked how far a job is.
        asked: AtomicUsize,
    }

    impl Cloud {
        fn accepts(&self, job: CloudJobId) {
            self.names.lock().unwrap().push_back(job);
        }

        fn moves(&self, job: CloudJobId, status: &'static str) {
            self.phases.lock().unwrap().insert(job, status);
        }

        fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }
    }

    impl CloudTransportPort for Cloud {
        fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
            match request.route() {
                CloudRoute::JobDispatch => {
                    Ok(CloudAnswer::Accepted { job: self.names.lock().unwrap().pop_front().expect("a scripted job") })
                }
                CloudRoute::JobStatus => {
                    self.asked.fetch_add(1, Ordering::SeqCst);
                    let job = request.job().unwrap();
                    let status = self.phases.lock().unwrap().get(job).copied().unwrap_or("queued");
                    let body = serde_json::json!({
                        "schema_version": 1, "job_id": job.as_str(), "status": status, "autonomy": "pipeline",
                        "kind": "code-review", "progress": { "phase": status }, "artifact_ids": [], "result": null,
                        "error": null,
                    });
                    Ok(CloudAnswer::Body(body.to_string().into_bytes()))
                }
                route => panic!("nothing here asks for {route:?}"),
            }
        }

        fn reconcile_by_request_id(&self, _: AccountEpoch, _: &RequestId) -> ReconcileFinding {
            ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport }
        }
    }

    /// A clock whose monotonic half stands still while the machine sleeps, as on macOS.
    struct Clock {
        awake: ManualClock,
        slept_millis: AtomicI64,
        /// How far ahead of UTC the clock on the wall is, in minutes.
        wall: AtomicI32,
    }

    impl Clock {
        fn advance_millis(&self, millis: u32) {
            self.awake.advance_millis(millis);
        }

        fn sleep_millis(&self, millis: u32) {
            self.slept_millis.fetch_add(i64::from(millis), Ordering::SeqCst);
        }
    }

    impl ClockPort for Clock {
        fn now_utc(&self) -> UtcTimestamp {
            let awake = self.awake.now_utc().epoch_millis();
            UtcTimestamp::from_epoch_millis(awake + self.slept_millis.load(Ordering::SeqCst))
        }

        fn monotonic(&self) -> MonotonicInstant {
            self.awake.monotonic()
        }

        fn local_offset_seconds(&self, _: UtcTimestamp) -> i32 {
            self.wall.load(Ordering::SeqCst) * 60
        }
    }

    type File = Arc<Mutex<Option<Vec<u8>>>>;

    fn read(file: &File) -> RawReadOutcome {
        file.lock().unwrap().clone().map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes)
    }

    /// The run ledger and the pending cloud runs of the data root, as they were last written.
    #[derive(Clone, Default)]
    struct Disk {
        automations: File,
        cloud: Arc<[File; 2]>,
    }

    impl Disk {
        fn cloud(&self, file: CloudStateFile) -> &File {
            &self.cloud[usize::from(file == CloudStateFile::PendingRuns)]
        }
    }

    impl AutomationStoragePort for Disk {
        fn read(&self) -> Result<RawReadOutcome, StorageFailure> {
            Ok(read(&self.automations))
        }

        fn write(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            *self.automations.lock().unwrap() = Some(bytes.to_vec());
            Ok(())
        }
    }

    impl CloudStoragePorts for Disk {
        fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
            Ok(read(self.cloud(file)))
        }

        fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            *self.cloud(file).lock().unwrap() = Some(bytes.to_vec());
            Ok(())
        }
    }

    /// What outlives the desktop.
    struct World {
        name: String,
        /// The folder it opens with.
        workspace: Option<&'static Path>,
        disk: Disk,
        clock: Arc<Clock>,
        ids: Arc<SequentialIdMint>,
        engines: Arc<Engines>,
        cloud: Arc<Cloud>,
    }

    impl World {
        fn new(name: &str) -> Self {
            let awake = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
            // The last folder is kept in the data root, so no run finds that of the one before it.
            let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
            Self {
                name: format!("cp-automation-{started}-{name}"),
                workspace: None,
                disk: Disk::default(),
                clock: Arc::new(Clock { awake, slept_millis: AtomicI64::new(0), wall: AtomicI32::new(480) }),
                ids: Arc::default(),
                engines: Arc::default(),
                cloud: Arc::default(),
            }
        }

        /// This process as the one of the data root, once the desktop before has gone.
        fn claim(&self) -> RunningInstance {
            let options = crate::LaunchOptions {
                mode: crate::LaunchMode::Window,
                data_root: Some(std::env::temp_dir().join(&self.name)),
                workspace: None,
                deep_links: Vec::new(),
            };
            match crate::claim_data_root(&options).unwrap() {
                codepuppy_platform::InstanceClaim::First(instance) => instance,
                taken => panic!("another desktop runs: {taken:?}"),
            }
        }

        /// The desktop, started over what is on disk. No window is open and nothing is restored yet.
        fn start(&self) -> DesktopHost {
            let host = self.assembled();
            host.answer_launches(self.claim()).unwrap();
            host
        }

        /// The same before it has the data root.
        fn assembled(&self) -> DesktopHost {
            let root = std::env::temp_dir().join(&self.name);
            let data_root = DataRootKey::of_path(&root);
            let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
            let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let mut environment = HostEnvironment::system(|_| None);
            environment.clock = self.clock.clone();
            environment.ids = self.ids.clone();
            environment.start = StartOrder::AfterFirstFrame;
            environment.cloud_transport = Some(self.cloud.clone());
            environment.workspace_fs = Some(Arc::new(codepuppy_platform::PlatformWorkspaceFs));
            let site = EngineSite {
                channel: BuildChannel::Dev,
                data_root,
                account_epoch: AccountEpoch::new(1),
                generation: EngineGeneration::new(1),
            };
            let (clock, ids) = (environment.clock.clone(), environment.ids.clone());
            let diagnostics = environment.diagnostics.clone();
            let engine = Arc::new(LazyEngine::new(self.engines.clone(), site, clock, ids, diagnostics));
            environment.engine = Some(engine.clone());
            let config = crate::bootstrap::launch_config(self.workspace).unwrap();
            let host = composition.desktop_host(config, environment);

            let scheduled = engine.automation(ActivationPolicy::OnSchedule, ActivationReason::ScheduledTask);
            let automations =
                AutomationHost::unread(Box::new(self.disk.clone()), Some(Arc::new(scheduled)), Some(engine));
            let mut core = host.core.borrow_mut();
            let (ids, clock) = (Arc::clone(&core.kernel.ids), Arc::clone(&core.kernel.clock));
            core.automation = AutomationScope::start(automations, ids, clock);
            core.cloud.set_storage(Arc::new(self.disk.clone()));
            drop(core);
            host
        }

        /// The desktop as the operating system starts it for its schedule alone: no window.
        fn start_for_schedule(&self) -> DesktopHost {
            let host = self.start();
            let plan = BackgroundPlan { id: String::from("schedule"), revision: 1 };
            assert_eq!(host.resume_background_schedule(&plan), BackgroundResume::Resumed);
            host
        }

        /// Records an automation that is due in an hour and may work for long, then ends the desktop again.
        fn with_hourly(self) -> Self {
            let host = self.start();
            host.upsert_automation(self.hourly()).unwrap();
            let options = Some(TaskOptions { max_minutes: 120, ..TaskOptions::default() });
            let edit = TaskEdit { options, ..TaskEdit::default() };
            host.core
                .borrow_mut()
                .automation_inline(|host, ids, clock| host.update(&hourly(), edit, ids, clock))
                .unwrap();
            self
        }

        fn hourly(&self) -> AutomationTask {
            AutomationTask {
                id: hourly(),
                name: String::from("brief"),
                prompt: String::from("write the brief"),
                enabled: true,
                schedule: ScheduleSpec::Interval { every_minutes: 60 },
                overlap: OverlapPolicy::Skip,
                catch_up: CatchUpPolicy::SkipMissed,
                anchor: self.clock.now_utc(),
                next_due: None,
                queued: None,
            }
        }

        /// Records an automation on `schedule`, then ends the desktop again. It is 13:46 on the wall.
        fn with(self, schedule: ScheduleSpec) -> Self {
            self.start().upsert_automation(AutomationTask { schedule, ..self.hourly() }).unwrap();
            self
        }

        fn inbox(&self) -> &Inbox {
            &self.engines.inbox
        }

        fn pass(&self, time: Duration) {
            self.clock.advance_millis(u32::try_from(time.as_millis()).unwrap());
        }
    }

    fn hourly() -> AutomationId {
        AutomationId::new("hourly").unwrap()
    }

    fn report() -> PreviewResourceRef {
        let workspace_id = WorkspaceId::new("wrk_reports").unwrap();
        PreviewResourceRef::WorkspaceFile { workspace_id, relative_path: String::from("brief.md") }
    }

    fn completed() -> TurnOutcome {
        TurnOutcome::Completed { report: report() }
    }

    // ── driving the host ────────────────────────────────────────────────────────────────────

    /// What keeps the application going, window or not: the schedule, then what the background did.
    fn turn(host: &DesktopHost) {
        host.poll_automation_schedule();
        host.poll_background();
        std::thread::sleep(Duration::from_millis(1));
    }

    fn drive(host: &DesktopHost, what: &str, done: impl Fn(&DesktopHost) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(host) {
            assert!(Instant::now() < deadline, "{what} did not happen: {:?}", runs(host));
            turn(host);
        }
    }

    /// Goes on until everything handed to the background has ended, and then for a while longer.
    fn rest(host: &DesktopHost) {
        drive(host, "rest", |host| host.pending_background_jobs() == 0);
        (0..20).for_each(|_| turn(host));
        drive(host, "rest", |host| host.pending_background_jobs() == 0);
    }

    fn runs(host: &DesktopHost) -> Vec<RunRecord> {
        host.automation_snapshot().map(|state| state.runs).unwrap_or_default()
    }

    fn only_run(host: &DesktopHost) -> RunRecord {
        let runs = runs(host);
        assert_eq!(runs.len(), 1, "{runs:?}");
        runs[0].clone()
    }

    fn runs_now(host: &DesktopHost) -> bool {
        runs(host).last().is_some_and(|run| matches!(run.phase, RunPhase::Running { .. }))
    }

    fn has_ended(host: &DesktopHost) -> bool {
        runs(host).last().is_some_and(|run| run.phase.is_terminal())
    }

    /// A window on the automations page, drawn with everything restored.
    fn open(host: &DesktopHost) -> (WindowId, Runtime<crate::WindowShell>) {
        let shell = host.open_window(Surface::Automations);
        let window = shell.window();
        let mut rt = shell.headless((960.0, 2000.0), Env::new(false, 2.0));
        rt.frame(0.0);
        host.schedule_l2_restore();
        host.flush_background();
        redraw(&mut rt);
        (window, rt)
    }

    fn redraw(rt: &mut Runtime<crate::WindowShell>) {
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
    }

    fn press(rt: &mut Runtime<crate::WindowShell>, key: &str) {
        redraw(rt);
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is not drawn"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        redraw(rt);
    }

    /// The text of the element `key` as it is drawn now.
    fn drawn(rt: &mut Runtime<crate::WindowShell>, key: &str) -> Option<String> {
        redraw(rt);
        rt.elements().into_iter().find(|element| element.key.as_deref() == Some(key)).and_then(|element| element.text)
    }

    /// Clicks into the text field `field` and types `text` on the keyboard.
    fn type_into(rt: &mut Runtime<crate::WindowShell>, field: &str, text: &str) {
        press(rt, field);
        rt.key(KeyEvent { key: Key::Text(text.to_owned()), mods: Mods::NONE });
        redraw(rt);
    }

    /// The badge `key` of the page of `window`.
    fn badge(host: &DesktopHost, window: WindowId, key: &str) -> Option<&'static str> {
        match host.page(window).unwrap().find(key)? {
            codepuppy_ui::Node::Badge { label: codepuppy_ui::ChoiceLabel::Message(label), .. } => Some(*label),
            other => panic!("{key} is no badge: {other:?}"),
        }
    }

    // ── the schedule ────────────────────────────────────────────────────────────────────────

    #[test]
    fn a_due_slot_runs_to_its_end_with_no_window_open_on_the_engine_of_the_conversations() {
        let world = World::new("windowless").with_hourly();
        let host = world.start_for_schedule();
        rest(&host);
        assert!(!host.poll_automation_schedule(), "nothing is due yet");
        assert_eq!(world.engines.starts(), [], "waiting for a slot takes no engine");

        assert!(!host.core.borrow().start.account_known(), "nor whose computer this is");
        world.clock.advance_millis(HOUR);
        let signed_in_first = |host: &DesktopHost| {
            let looked = host.core.borrow().start.account_known();
            assert!(looked || world.engines.starts().is_empty(), "an engine started before anybody knew for whom");
            runs_now(host)
        };
        drive(&host, "the run", signed_in_first);
        let run = only_run(&host);
        rest(&host);
        assert!(runs_now(&host), "that the engine took the prompt is no success");
        world.clock.advance_millis(HOUR / 2);
        rest(&host);
        assert_eq!(world.engines.stops(), 0, "a run that takes long keeps its engine");

        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        assert_eq!(
            only_run(&host),
            RunRecord { phase: RunPhase::Succeeded { report: report() }, updated_at: world.clock.now_utc(), ..run }
        );
        assert_eq!(world.inbox().counts(), (1, 1, 1));
        assert_eq!(world.engines.starts(), [EnginePurpose::Interactive]);
        assert!(host.core.borrow().windows.ids().is_empty());

        // Nothing holds the engine any more, and the next slot is a run of its own.
        world.clock.advance_millis(HOUR / 2);
        drive(&host, "the next run", |host| runs(host).len() == 2 && runs_now(host));
        assert_eq!(world.inbox().counts(), (2, 2, 2));
    }

    #[test]
    fn the_schedule_of_the_operating_system_runs_a_due_slot_to_its_end_by_itself() {
        let world = World::new("by-itself").with_hourly();
        let host = world.start();
        world.clock.advance_millis(HOUR);
        let plan = BackgroundPlan { id: String::from("schedule"), revision: 1 };
        let deadline = Instant::now() + PATIENCE;
        // Only the turn itself moves on; nobody polls, presses or wakes anything.
        let ended = || {
            assert!(Instant::now() < deadline, "the run did not end: {:?}", runs(&host));
            if runs_now(&host) && world.inbox().counts() == (1, 1, 1) {
                world.inbox().finish(&only_run(&host), completed());
                world.pass(FOLLOW_EVERY);
            }
            has_ended(&host)
        };
        assert_eq!(host.run_background_schedule(&plan, ended), BackgroundResume::Resumed);
        assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
        assert_eq!((world.inbox().counts(), world.engines.starts()), ((1, 1, 1), vec![EnginePurpose::Interactive]));
        assert!(host.core.borrow().windows.ids().is_empty());

        let idle = World::new("nothing-scheduled").start();
        let never = || panic!("without a schedule there is nothing to stay for");
        assert_eq!(idle.run_background_schedule(&plan, never), BackgroundResume::NothingScheduled);
    }

    #[test]
    fn an_open_window_keeps_the_schedule_going_whatever_page_it_shows() {
        let world = World::new("window-only").with_hourly();
        let host = world.start();
        let mut rt = host.open_window(Surface::Settings).headless((960.0, 900.0), Env::new(false, 2.0));
        rt.frame(0.0);
        host.schedule_l2_restore();
        world.clock.advance_millis(HOUR);
        let deadline = Instant::now() + PATIENCE;
        while !has_ended(&host) {
            assert!(Instant::now() < deadline, "the frames did not run the slot: {:?}", runs(&host));
            // Nothing but the frames the window draws anyway.
            rt.frame(1.0 / 60.0);
            std::thread::sleep(Duration::from_millis(1));
            if runs_now(&host) && world.inbox().counts() == (1, 1, 1) {
                world.inbox().finish(&only_run(&host), completed());
                world.pass(FOLLOW_EVERY);
            }
        }
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    #[test]
    fn a_due_slot_is_left_to_the_process_that_has_the_data_root() {
        let world = World::new("not-its-own").with_hourly();
        let host = world.assembled();
        let plan = BackgroundPlan { id: String::from("schedule"), revision: 1 };
        assert_eq!(host.resume_background_schedule(&plan), BackgroundResume::Resumed);
        world.clock.advance_millis(HOUR);
        for _ in 0..50 {
            host.on_system_wake();
            host.poll_automation_schedule();
        }
        assert_eq!((host.tick_automations(), runs(&host).len()), (Ok(0), 0));
        assert_eq!(world.inbox().counts(), (0, 0, 0));

        host.answer_launches(world.claim()).unwrap();
        drive(&host, "the run", runs_now);
        assert_eq!(runs(&host).len(), 1);
    }

    #[test]
    fn a_burst_of_wakes_and_polls_starts_a_due_slot_once() {
        let world = World::new("burst").with_hourly();
        let host = world.start_for_schedule();
        world.engines.hold(true);
        world.clock.advance_millis(HOUR);
        let handed_over = (0..50).filter(|_| host.on_system_wake() | host.poll_automation_schedule()).count();
        assert_eq!(handed_over, 1, "while the slot is on its way there is nothing to do");
        world.engines.hold(false);
        drive(&host, "the run", runs_now);
        let run = only_run(&host);
        for _ in 0..50 {
            host.on_system_wake();
            turn(&host);
        }
        rest(&host);
        assert_eq!(only_run(&host).run_id, run.run_id);

        // The same burst after a restart in the same slot.
        drop(host);
        let host = world.start_for_schedule();
        for _ in 0..50 {
            host.on_system_wake();
            turn(&host);
        }
        rest(&host);
        assert_eq!((only_run(&host).run_id, only_run(&host).staged), (run.run_id, run.staged));
        assert_eq!(world.inbox().counts(), (1, 1, 1), "one slot, one execution");
    }

    #[test]
    fn a_wake_after_sleeping_through_slots_follows_the_catch_up_rule_once() {
        let world = World::new("slept").with_hourly();
        let host = world.start_for_schedule();
        world.clock.advance_millis(3 * HOUR + HOUR / 2);
        host.on_system_wake();
        rest(&host);
        assert_eq!((runs(&host), world.engines.starts()), (Vec::new(), Vec::new()), "missed slots take no engine");
        assert!(!host.on_system_wake(), "they are settled");
        world.clock.advance_millis(HOUR / 2);
        host.on_system_wake();
        drive(&host, "the slot after the sleep", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    #[test]
    fn a_sleep_is_noticed_by_the_poll_alone_and_looks_a_run_up_at_once() {
        let world = World::new("sleep-noticed").with_hourly();
        let host = world.start_for_schedule();
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        world.pass(FOLLOW_EVERY);
        rest(&host);
        world.inbox().finish(&only_run(&host), completed());
        rest(&host);
        assert!(runs_now(&host), "it was looked up a moment ago");
        // Nobody says that the machine slept, and no time passed for the monotonic clock.
        world.clock.sleep_millis(HOUR / 2);
        drive(&host, "the end", has_ended);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    #[test]
    fn an_engine_that_does_not_start_leaves_the_slot_due_and_the_page_says_why() {
        let world = World::new("start-fails").with_hourly();
        let host = world.start();
        let (window, _rt) = open(&host);
        let elsewhere = host.open_window(Surface::Settings).window();
        world.engines.fail_next();
        world.clock.advance_millis(HOUR);
        drive(&host, "the refusal", |host| host.job_error(window).is_some());
        assert_eq!(host.job_error(window), Some(AutomationError::EngineOffline.into()));
        assert_eq!(host.job_error(elsewhere), None);
        rest(&host);
        assert_eq!((runs(&host).len(), world.engines.starts().len()), (0, 1), "nothing is recorded or asked again yet");

        world.pass(RETRY_AFTER);
        drive(&host, "the run", runs_now);
        assert_eq!((world.inbox().counts(), world.engines.starts().len()), ((1, 1, 1), 2));
    }

    /// What the read-only field `key` of the page holds.
    fn shown(rt: &mut Runtime<crate::WindowShell>, key: &str) -> Option<String> {
        drawn(rt, &codepuppy_ui::widgets::preview_text_key(key))
    }

    #[test]
    fn nine_in_the_morning_is_nine_on_the_wall_wherever_the_computer_is() {
        let world = World::new("wall").with(ScheduleSpec::cron("0 9 * * *").unwrap());
        let host = world.start();
        let (_, mut rt) = open(&host);
        assert_eq!(shown(&mut rt, "automation/schedule").as_deref(), Some("每天 09:00"));
        assert_eq!(shown(&mut rt, "automation/next-run").as_deref(), Some("明天 09:00"));

        // It is flown to New York, where it is one o'clock at night.
        world.clock.wall.store(-300, Ordering::SeqCst);
        rest(&host);
        assert_eq!(world.engines.starts(), []);
        world.pass(ZONE_EVERY);
        rest(&host);
        assert_eq!(shown(&mut rt, "automation/next-run").as_deref(), Some("今天 09:00"));
        assert!(!host.poll_automation_schedule(), "the zone was read a moment ago");
        world.pass(Duration::from_secs(8 * 3600));
        rest(&host);
        assert_eq!(runs(&host), [], "it is not nine there yet");
        world.pass(Duration::from_secs(5 * 60));
        drive(&host, "the run at nine", runs_now);
        assert_eq!(shown(&mut rt, "automation/next-run").as_deref(), Some("明天 09:00"));
        assert_eq!(drawn(&mut rt, "automation/run-0-label").as_deref(), Some("今天 09:00"));
    }

    #[test]
    fn a_press_pauses_all_and_what_passed_meanwhile_is_not_made_up_for() {
        let world = World::new("paused").with_hourly();
        let host = world.start();
        let (_, mut rt) = open(&host);
        press(&mut rt, "automation/pause-all");
        rest(&host);
        assert!(host.automation_snapshot().unwrap().paused);
        assert!(!has(&mut rt, "automation/next-run"));
        world.clock.advance_millis(3 * HOUR);
        host.on_system_wake();
        rest(&host);
        assert_eq!((runs(&host), world.engines.starts()), (Vec::new(), Vec::new()));

        // What the user starts runs all the same.
        press(&mut rt, "automation/run-now");
        drive(&host, "the run", runs_now);
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);

        press(&mut rt, "automation/pause-all");
        rest(&host);
        assert_eq!(runs(&host).len(), 1, "no slot of the pause is made up for");
        world.clock.advance_millis(HOUR);
        drive(&host, "the next slot", |host| runs(host).len() == 2);
    }

    // ── a start by the system ───────────────────────────────────────────────────────────────

    /// The times the system starts the application at for the hourly task, which was made 40 seconds after
    /// 13:46.
    fn each_hour() -> Vec<WakeTimes> {
        vec![WakeTimes::At(vec![WakeTime { month: None, day: None, weekday: None, hour: None, minute: Some(47) }])]
    }

    #[test]
    fn the_system_hears_when_the_application_has_to_be_there_once_for_every_change() {
        let world = World::new("jobs").with_hourly();
        let jobs = Jobs::left_for(world.hourly(), &LocalZone::fixed(480));
        assert_eq!(jobs.times(), each_hour());
        let host = world.start();
        host.wake_by(jobs.wakes());
        // Before the ledger was read nobody knows what is due, and the jobs of the last run stay.
        host.on_system_wake();
        rest(&host);
        assert_eq!((jobs.times(), jobs.asked()), (each_hour(), 0));
        let (_, mut rt) = open(&host);
        rest(&host);
        assert_eq!((jobs.times(), jobs.asked()), (each_hour(), 1));
        // A run changes nothing of it.
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        rest(&host);
        assert_eq!(jobs.asked(), 1);

        press(&mut rt, "automation/pause-all");
        rest(&host);
        assert_eq!(jobs.times(), []);
        jobs.refuse(Some(SystemFailure::NotPermitted));
        press(&mut rt, "automation/pause-all");
        rest(&host);
        assert_eq!((jobs.times(), jobs.asked()), (Vec::new(), 2), "whoever turned it off is not asked again");
        jobs.refuse(None);
        press(&mut rt, "automation/enabled");
        rest(&host);
        press(&mut rt, "automation/enabled");
        // What was changed last is told although the application quits at once.
        host.shutdown(PATIENCE);
        assert_eq!(jobs.times(), each_hour());
    }

    // ── the end of a run ────────────────────────────────────────────────────────────────────

    /// The hourly run in `host` ends as `outcome` says.
    fn run_to_end(world: &World, host: &DesktopHost, outcome: TurnOutcome) -> RunRecord {
        let before = runs(host).len();
        world.clock.advance_millis(HOUR);
        drive(host, "the run", |host| runs(host).len() > before && runs_now(host));
        world.inbox().finish(runs(host).last().unwrap(), outcome);
        world.pass(FOLLOW_EVERY);
        drive(host, "the end", has_ended);
        rest(host);
        runs(host).last().unwrap().clone()
    }

    #[test]
    fn the_end_of_a_run_is_told_with_a_sound_and_a_click_on_it_opens_the_run() {
        let world = World::new("told").with_hourly();
        let center = Center::with(NotificationPermission::Allowed);
        let host = world.start();
        host.notify_by(center.notices());
        let (window, mut rt) = open(&host);
        let run = run_to_end(&world, &host, completed());
        let target = NotificationTarget::Run { automation: hourly(), run: run.run_id.clone() };
        let told = center.shown();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!((told[0].title.as_str(), told[0].body.as_str()), ("⏱ brief", "已完成"));
        assert_eq!((told[0].sound, &told[0].target), (true, &target));

        host.set_surface(window, Surface::Settings);
        center.click(&told[0]);
        let deadline = Instant::now() + PATIENCE;
        while host.preview_pane(window).is_none_or(|pane| pane.current().is_none()) {
            assert!(Instant::now() < deadline, "the click opened nothing");
            redraw(&mut rt);
        }
        assert_eq!(host.preview_pane(window).unwrap().current().unwrap().resource, report());

        // One that failed is on its page, and another task of the user stays quiet.
        world.inbox().say("第一行");
        let failed = run_to_end(&world, &host, TurnOutcome::Failed);
        assert_eq!((center.shown()[1].body.as_str(), failed.summary), ("没能完成", None));
        host.set_surface(window, Surface::Settings);
        center.click(&center.shown()[1]);
        redraw(&mut rt);
        assert!(host.shows(window, Surface::Automations));
        let quiet =
            TaskEdit { options: Some(TaskOptions { notify: false, ..TaskOptions::default() }), ..TaskEdit::default() };
        host.core.borrow_mut().automation_inline(|host, ids, clock| host.update(&hourly(), quiet, ids, clock)).unwrap();
        assert_eq!(run_to_end(&world, &host, completed()).summary.as_deref(), Some("第一行"));
        assert_eq!(center.shown().len(), 2);
    }

    #[test]
    fn a_run_that_is_found_ended_while_the_process_ends_is_told_as_well() {
        let world = World::new("told-last").with_hourly();
        let center = Center::with(NotificationPermission::Allowed);
        let host = world.start_for_schedule();
        host.notify_by(center.notices());
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        assert!(host.poll_automation_schedule());
        // Nobody looked at what the lane found.
        host.shutdown(PATIENCE);
        assert_eq!(center.shown().len(), 1);
    }

    #[test]
    fn the_first_end_of_a_run_asks_whether_it_may_be_told_and_nobody_else_does() {
        let world = World::new("asked").with_hourly();
        let center = Center::with(NotificationPermission::NotAsked);
        let host = world.start();
        host.notify_by(center.notices());
        let (_, _rt) = open(&host);
        rest(&host);
        assert_eq!(center.asked(), 0, "nothing has ended yet");
        run_to_end(&world, &host, completed());
        assert_eq!((center.asked(), center.shown()), (1, Vec::new()));
        center.answer(NotificationPermission::Allowed);
        assert_eq!(center.shown().len(), 1, "it is told once that is allowed");
        center.answer(NotificationPermission::Denied);
        run_to_end(&world, &host, completed());
        assert_eq!((center.asked(), center.shown().len()), (0, 1), "whoever said no is not asked again");
    }

    #[test]
    fn a_click_that_starts_the_application_shows_the_run_once_the_automations_are_read() {
        let world = World::new("clicked").with_hourly();
        let host = world.start_for_schedule();
        let run = run_to_end(&world, &host, completed());
        host.shutdown(PATIENCE);
        drop(host);
        let center = Center::with(NotificationPermission::Allowed);
        let host = world.start();
        host.notify_by(center.notices());
        let ended = EndedRun { run, name: String::from("brief"), notify: true };
        center.click(&automation_binding::notice(&ended, Locale::ZhCn));
        let mut rt = host.open_window(Surface::Models).headless((960.0, 900.0), Env::new(false, 2.0));
        let window = host.open_windows()[0].window();
        let deadline = Instant::now() + PATIENCE;
        while host.preview_pane(window).is_none_or(|pane| pane.current().is_none()) {
            assert!(Instant::now() < deadline, "the run was lost");
            rt.frame(1.0 / 60.0);
            host.schedule_l2_restore();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(host.preview_pane(window).unwrap().current().unwrap().resource, report());
        assert_eq!(center.shown(), [], "what ended before is no news");
    }

    #[test]
    fn a_ledger_nobody_can_read_and_a_process_beside_the_one_of_the_data_root_leave_the_jobs_alone() {
        let world = World::new("jobs-unread").with_hourly();
        let jobs = Jobs::left_for(world.hourly(), &LocalZone::fixed(480));
        let beside = world.assembled();
        beside.wake_by(jobs.wakes());
        beside.resume_background_schedule(&BackgroundPlan { id: String::from("beside"), revision: 1 });
        (0..20).for_each(|_| turn(&beside));
        beside.shutdown(PATIENCE);
        *world.disk.automations.lock().unwrap() = Some(b"{ torn".to_vec());
        let host = world.start();
        host.wake_by(jobs.wakes());
        let (_, _rt) = open(&host);
        rest(&host);
        host.shutdown(PATIENCE);
        assert_eq!((jobs.asked(), jobs.times()), (0, each_hour()));
    }

    /// Beside a process that waits for a run: the engine ends every turn that runs.
    fn ends_every_turn(world: &World) -> impl Drop + use<> {
        struct Ends(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);
        impl Drop for Ends {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
                self.1.take().unwrap().join().unwrap();
            }
        }
        let over = Arc::new(AtomicBool::new(false));
        let (engines, clock, stop) = (world.engines.clone(), world.clock.clone(), over.clone());
        let ends = move || {
            while !stop.load(Ordering::SeqCst) {
                let mut items = engines.inbox.items.lock().unwrap();
                for item in items.values_mut().filter(|item| matches!(item, Item::Running)) {
                    *item = Item::Finished(completed());
                }
                drop(items);
                clock.advance_millis(200);
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        Ends(over, Some(std::thread::spawn(ends)))
    }

    /// What becomes of a wake. One that stays more than three times as long as it may, on the clock of
    /// `world`, is ended as a user would: by opening the application.
    fn woken(world: &World, host: &DesktopHost) -> Woken {
        let (clock, over) = (world.clock.clone(), Arc::new(AtomicBool::new(false)));
        let latest = clock.now_utc().epoch_millis() + 3 * i64::try_from(GIVES_UP_AFTER.as_millis()).unwrap();
        // Where nothing moves that clock.
        let until = Instant::now() + Duration::from_secs(60);
        std::thread::scope(|scope| {
            scope.spawn({
                let over = over.clone();
                move || {
                    while !over.load(Ordering::SeqCst) {
                        if clock.now_utc().epoch_millis() > latest || Instant::now() > until {
                            starts_again(world, crate::LaunchMode::Window);
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            });
            let woken = host.run_woken();
            over.store(true, Ordering::SeqCst);
            woken
        })
    }

    #[test]
    fn a_process_the_system_starts_does_what_is_due_without_a_window_and_ends() {
        let world = World::new("woken").with_hourly();
        let (jobs, center) = (Arc::new(Jobs::default()), Center::with(NotificationPermission::Allowed));
        world.clock.advance_millis(HOUR);
        let host = world.start();
        host.wake_by(jobs.wakes());
        host.notify_by(center.notices());
        let ends = ends_every_turn(&world);
        assert_eq!(woken(&world, &host), Woken::Done);
        drop(ends);
        assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
        assert_eq!(center.shown().len(), 1, "the user hears of it before the process ends");
        assert_eq!(world.inbox().counts(), (1, 1, 1));
        assert!(host.core.borrow().windows.ids().is_empty());
        host.shutdown(PATIENCE);
        assert_eq!(jobs.times(), each_hour(), "the next time is told as well");
        drop(host);

        // The next one comes when nothing is due.
        let host = world.start();
        let since = Instant::now();
        assert_eq!(woken(&world, &host), Woken::Done);
        assert!(since.elapsed() < Duration::from_secs(3), "it stays {:?}", since.elapsed());
        assert_eq!((runs(&host).len(), world.engines.starts().len()), (1, 1));
        // And one without anything to do at all.
        let idle = World::new("woken-for-nothing");
        assert_eq!(woken(&idle, &idle.start()), Woken::Done);
    }

    #[test]
    fn a_wake_gives_up_when_nothing_starts_and_the_next_one_makes_up_for_it() {
        let world = World::new("woken-offline");
        let made_up_for = AutomationTask { catch_up: CatchUpPolicy::RunOnceOnWake, ..world.hourly() };
        world.start().upsert_automation(made_up_for).unwrap();
        world.clock.advance_millis(HOUR);
        let host = world.start();
        world.engines.go_offline(true);
        let ends = ends_every_turn(&world);
        let began = world.clock.now_utc().epoch_millis();
        assert_eq!(woken(&world, &host), Woken::Done);
        let stayed = Duration::from_millis((world.clock.now_utc().epoch_millis() - began).unsigned_abs());
        assert!(stayed >= GIVES_UP_AFTER && stayed < 2 * GIVES_UP_AFTER, "it stayed {stayed:?}");
        assert!(world.engines.starts().len() > 1, "it tried once only");
        assert_eq!(runs(&host), [], "nothing is recorded, so the slot is still due");
        world.engines.go_offline(false);
        host.shutdown(PATIENCE);
        drop(host);
        let host = world.start();
        assert_eq!(woken(&world, &host), Woken::Done);
        drop(ends);
        assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
    }

    /// Another process of the application starts for `mode` on the data root of `world`, and what became of
    /// it.
    fn starts_again(world: &World, mode: crate::LaunchMode) -> std::thread::JoinHandle<bool> {
        let data_root = Some(std::env::temp_dir().join(&world.name));
        let options = crate::LaunchOptions { mode, data_root, workspace: None, deep_links: Vec::new() };
        std::thread::spawn(move || {
            matches!(crate::claim_data_root(&options), Ok(codepuppy_platform::InstanceClaim::HandedOver))
        })
    }

    #[test]
    fn whoever_opens_the_application_during_a_wake_gets_the_window_of_that_process() {
        let world = World::new("woken-opened").with_hourly();
        world.clock.advance_millis(HOUR);
        let host = world.start();
        world.engines.hold(true);
        let (wake, opened) = (starts_again(&world, crate::LaunchMode::Wake), Arc::new(AtomicBool::new(false)));
        let user = std::thread::spawn({
            let name = world.name.clone();
            let opened = opened.clone();
            move || {
                assert!(wake.join().unwrap(), "another wake of the system goes to the process that runs");
                opened.store(true, Ordering::SeqCst);
                let options = crate::LaunchOptions {
                    mode: crate::LaunchMode::Window,
                    data_root: Some(std::env::temp_dir().join(name)),
                    workspace: None,
                    deep_links: vec![String::from("codepuppy://settings?section=memory")],
                };
                matches!(crate::claim_data_root(&options), Ok(codepuppy_platform::InstanceClaim::HandedOver))
            }
        });
        assert_eq!(host.run_woken(), Woken::WindowAsked);
        assert!(opened.load(Ordering::SeqCst), "a wake asks for no window");
        assert!(host.core.borrow().windows.ids().is_empty());
        world.engines.hold(false);

        let mut rt = host.open_window(Surface::Automations).headless((960.0, 900.0), Env::new(false, 2.0));
        let window = host.open_windows()[0].window();
        let deadline = Instant::now() + PATIENCE;
        while host.window(window).unwrap().surface != Surface::Settings || !runs_now(&host) {
            assert!(Instant::now() < deadline, "the link or the run was lost: {:?}", runs(&host));
            rt.frame(1.0 / 60.0);
            host.schedule_l2_restore();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(user.join().unwrap(), "whoever started it hears that it was taken");
        assert_eq!(world.inbox().counts(), (1, 1, 1), "one host, one run");
    }

    #[test]
    fn a_wake_that_reaches_an_open_window_runs_what_is_due_and_brings_nothing_forward() {
        let world = World::new("woken-running").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        rest(&host);
        // The computer slept; nobody looked since.
        world.clock.sleep_millis(HOUR);
        let wake = starts_again(&world, crate::LaunchMode::Wake);
        let deadline = Instant::now() + PATIENCE;
        while !wake.is_finished() || !runs_now(&host) {
            assert!(Instant::now() < deadline, "the wake got lost");
            rt.frame(1.0 / 60.0);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(wake.join().unwrap());
        assert_eq!((host.open_windows().len(), host.window(window).unwrap().surface), (1, Surface::Automations));
        assert_eq!(host.job_error(window), None);
    }

    fn has(rt: &mut Runtime<crate::WindowShell>, key: &str) -> bool {
        redraw(rt);
        rt.find(key).is_some()
    }

    // ── one engine for the runs and the conversations ───────────────────────────────────────

    fn session(id: &str) -> SessionId {
        SessionId::new(id).unwrap()
    }

    /// A chat of the user whose turn runs, on the engine that runs or on one that starts for it.
    fn chat_turn(host: &DesktopHost, id: &str) -> (Arc<LazyEngine>, EngineGeneration) {
        let engine = host.core.borrow().server.engine().cloned().unwrap();
        let owner = LeaseOwner::Session { id: session(id) };
        let held = engine.request_blocking(owner, EngineDemand::user("conversation.send")).unwrap();
        let generation = held.ports().generation;
        engine.turn_started_in(&session(id), generation);
        engine.give_back(held);
        (engine, generation)
    }

    #[test]
    fn a_run_and_a_chat_share_one_engine_that_stops_once_neither_needs_it() {
        for chat_first in [true, false] {
            let world = World::new(if chat_first { "shared-chat-first" } else { "shared-run-first" }).with_hourly();
            let host = world.start_for_schedule();
            let turn = chat_first.then(|| chat_turn(&host, "ses_chat"));
            world.clock.advance_millis(HOUR);
            drive(&host, "the run", runs_now);
            let (engine, generation) = turn.unwrap_or_else(|| chat_turn(&host, "ses_chat"));
            assert_eq!(world.engines.starts(), [EnginePurpose::Interactive], "chat first: {chat_first}");
            assert_eq!(engine.running_generation(), Some(generation));

            // Each keeps the engine for as long as it works, whichever ends first.
            let end_run = || {
                world.inbox().finish(&only_run(&host), completed());
                world.pass(FOLLOW_EVERY);
                drive(&host, "the end", has_ended);
            };
            let end_chat = || engine.turn_ended_in(&session("ses_chat"), generation);
            let ends: [&dyn Fn(); 2] = if chat_first { [&end_run, &end_chat] } else { [&end_chat, &end_run] };
            for (index, end) in ends.into_iter().enumerate() {
                assert_eq!(world.engines.stops(), 0, "one of them still works: {index}");
                end();
                rest(&host);
                world.clock.advance_millis(HOUR / 4);
                rest(&host);
            }
            assert_eq!((world.engines.stops(), world.engines.starts().len()), (1, 1), "nothing needs it any more");
            assert_eq!(world.inbox().counts(), (1, 1, 1));
        }
    }

    #[test]
    fn what_a_run_does_and_asks_for_reaches_no_window_while_a_chat_beside_it_is_asked_as_ever() {
        let workspace = Some(Path::new(env!("CARGO_MANIFEST_DIR")));
        let world = World { workspace, ..World::new("shared-approvals") }.with_hourly();
        let host = world.start();
        let (window, _rt) = open(&host);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        rest(&host);
        let run = only_run(&host).staged.session_id;
        chat_turn(&host, "ses_chat");
        // Each of them has a subagent, and one of the run has another.
        world.inbox().works_for.lock().unwrap().extend([
            (session("ses_run_child"), run.clone()),
            (session("ses_run_grandchild"), session("ses_run_child")),
            (session("ses_chat_child"), session("ses_chat")),
        ]);
        world.inbox().starts_turn(&run);
        for (index, asks) in
            [run.as_str(), "ses_run_child", "ses_chat", "ses_run_grandchild", "ses_chat_child"].iter().enumerate()
        {
            world.inbox().ask(&host, &session(asks), &format!("per_{index}"));
        }
        rest(&host);
        let asked = || -> Vec<String> {
            let core = host.core.borrow();
            let pending = core.approvals.view().pending.iter();
            let mut asked: Vec<String> = pending.map(|pending| pending.session.as_str().to_owned()).collect();
            asked.sort();
            asked
        };
        assert_eq!(asked(), ["ses_chat", "ses_chat_child"], "nobody attends the run, nor what works for it");
        assert!(
            host.core.borrow().conversation.snapshot().timeline(&run).is_none(),
            "a run is looked up, never followed"
        );
        assert_eq!(host.job_error(window), None);

        // Once the run has ended, whoever goes on in its session is asked like in any other.
        world.inbox().finish(&only_run(&host), completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        rest(&host);
        world.inbox().ask(&host, &run, "per_later");
        rest(&host);
        assert_eq!(asked().len(), 3);
    }

    // ── nobody attends a run ────────────────────────────────────────────────────────────────

    /// The sessions the extension goes by now.
    fn unattended(world: &World) -> Vec<String> {
        world.inbox().extension.known().into_iter().map(|listed| listed.session_id).collect()
    }

    #[test]
    fn a_run_is_known_as_unattended_before_its_turn_starts_and_no_longer_once_it_ended() {
        let world = World::new("unattended").with_hourly();
        let host = world.start_for_schedule();
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        let run = only_run(&host);
        let listed = UnattendedSession {
            session_id: run.staged.session_id.as_str().to_owned(),
            agent: Some(String::from("build")),
            prompt_id: run.staged.message_id.as_str().to_owned(),
        };
        assert_eq!(world.inbox().extension.known(), [listed]);
        assert_eq!(world.inbox().counts(), (1, 1, 1));

        // The same engine hears it once, however often the run is looked up.
        rest(&host);
        let told = world.inbox().extension.told();
        for _ in 0..3 {
            world.pass(FOLLOW_EVERY);
            rest(&host);
        }
        assert_eq!(world.inbox().extension.told(), told);

        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        assert_eq!(unattended(&world), [""; 0], "whoever goes on in that session is asked again");
    }

    #[test]
    fn an_engine_that_takes_the_place_of_a_lost_one_is_told_of_the_run_that_goes_on() {
        let world = World::new("unattended-lost").with_hourly();
        let host = world.start_for_schedule();
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        rest(&host);
        let run = only_run(&host);
        world.engines.crash();
        world.pass(FOLLOW_EVERY);
        drive(&host, "the next engine", |_| world.engines.starts().len() == 2);
        rest(&host);
        assert_eq!(unattended(&world), [run.staged.session_id.as_str()]);
        assert_eq!((only_run(&host).run_id, world.inbox().counts()), (run.run_id, (1, 1, 1)));
    }

    #[test]
    fn a_run_is_not_started_on_an_engine_that_does_not_confirm_that_nobody_attends_it() {
        for refusal in [UnattendedDelivery::Unanswered, UnattendedDelivery::NotDelivered] {
            let world = World::new(&format!("unattended-{refusal:?}")).with_hourly();
            let host = world.start();
            let (window, _rt) = open(&host);
            world.inbox().extension.answers.lock().unwrap().push_back(refusal);
            world.clock.advance_millis(HOUR);
            drive(&host, "the refusal", |host| host.job_error(window).is_some());
            rest(&host);
            assert_eq!((runs(&host).len(), world.inbox().counts()), (0, (0, 0, 0)), "nothing waits for a person");

            world.pass(RETRY_AFTER);
            drive(&host, "the run", runs_now);
            assert_eq!((runs(&host).len(), world.inbox().counts()), (1, (1, 1, 1)), "the slot was still due");
        }
    }

    #[test]
    fn a_staged_run_waits_for_the_next_engine_to_know_it_and_starts_there_once() {
        let world = World::new("unattended-staged").with_hourly();
        let host = world.start_for_schedule();
        world.inbox().lose(Loss::StageReceipt);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", |host| !runs(host).is_empty());
        rest(&host);
        world.engines.crash();
        world.inbox().unreachable.store(0, Ordering::SeqCst);
        world.inbox().extension.answers.lock().unwrap().push_back(UnattendedDelivery::Unanswered);
        world.pass(FOLLOW_EVERY);
        drive(&host, "the next engine", |_| world.inbox().extension.answers.lock().unwrap().is_empty());
        rest(&host);
        assert_eq!((only_run(&host).phase, world.inbox().counts()), (RunPhase::Staged, (1, 0, 0)));

        world.pass(FOLLOW_EVERY);
        drive(&host, "the turn", runs_now);
        assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)));
    }

    #[test]
    fn a_turn_lost_with_its_engine_starts_on_the_next_one_only_once_that_knows_nobody_attends_it() {
        let world = World::new("unattended-next").with_hourly();
        let host = world.start_for_schedule();
        world.inbox().lose(Loss::EngineAtSteer);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)));
        assert_eq!(unattended(&world), [only_run(&host).staged.session_id.as_str()]);

        // The next engine does not say so at first: the run waits, and nothing is lost.
        let world = World::new("unattended-next-silent").with_hourly();
        let host = world.start_for_schedule();
        world.inbox().lose(Loss::EngineAtSteer);
        let answers = [UnattendedDelivery::Acknowledged, UnattendedDelivery::Unanswered];
        world.inbox().extension.answers.lock().unwrap().extend(answers);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", |host| !runs(host).is_empty());
        rest(&host);
        assert_eq!((only_run(&host).phase, world.inbox().counts()), (RunPhase::Staged, (1, 0, 0)));
        world.pass(FOLLOW_EVERY);
        drive(&host, "the turn", runs_now);
        assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)));
    }

    #[test]
    fn a_run_whose_engine_ends_once_it_confirmed_is_staged_on_the_next_one_only_once_that_confirmed() {
        let world = World::new("unattended-stage").with_hourly();
        let host = world.start_for_schedule();
        world.inbox().lose(Loss::EngineOnceTold);
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        assert_eq!((world.engines.starts().len(), world.inbox().counts()), (2, (1, 1, 1)));
    }

    /// The task on disk asks to run as `agent`.
    fn asks_to_run_as(world: &World, agent: &str) {
        let mut file = world.disk.automations.lock().unwrap();
        let mut document: serde_json::Value = serde_json::from_slice(file.as_deref().unwrap()).unwrap();
        document["tasks"][0]["agent"] = agent.into();
        *file = Some(serde_json::to_vec(&document).unwrap());
    }

    #[test]
    fn a_task_that_asks_for_no_sandbox_is_refused_on_the_record_and_reaches_no_engine() {
        let world = World::new("unsandboxed").with_hourly();
        asks_to_run_as(&world, "codepuppy-unsandboxed");
        let host = world.start();
        let (window, mut rt) = open(&host);
        world.clock.advance_millis(HOUR);
        drive(&host, "the refusal", has_ended);
        rest(&host);
        let phase = only_run(&host).phase;
        assert_eq!(phase, RunPhase::Failed { reason: RunFailureReason::UnsandboxedRefused });
        let recorded = serde_json::to_value(phase).unwrap();
        assert_eq!(recorded, serde_json::json!({ "kind": "failed", "reason": "unsandboxed-refused" }));
        assert_eq!((world.inbox().counts(), world.engines.starts()), ((0, 0, 0), Vec::new()));
        assert_eq!(host.job_error(window), None);
        // The page has a note for this reason and for no other.
        assert!(drawn(&mut rt, "automation/last-run-note").is_some_and(|said| !said.is_empty()));

        // By hand it is no different.
        world.pass(FOLLOW_EVERY);
        press(&mut rt, "automation/run-now");
        drive(&host, "the second refusal", |host| runs(host).len() == 2);
        rest(&host);
        assert_eq!((world.inbox().counts(), world.engines.starts()), ((0, 0, 0), Vec::new()));
    }

    #[test]
    fn a_task_that_was_stored_with_another_tier_runs_on_the_automatic_one() {
        for agent in ["codepuppy-readonly", "codepuppy-ask"] {
            let world = World::new(agent).with_hourly();
            asks_to_run_as(&world, agent);
            let host = world.start_for_schedule();
            world.clock.advance_millis(HOUR);
            drive(&host, "the run", runs_now);
            assert_eq!(world.inbox().extension.known()[0].agent.as_deref(), Some("build"));
            assert_eq!(world.inbox().counts(), (1, 1, 1));
        }
    }

    // ── a run and the window it was started from ────────────────────────────────────────────

    #[test]
    fn closing_the_window_of_a_run_does_not_stop_it_while_the_engine_starts_or_the_turn_runs() {
        for while_starting in [true, false] {
            let world = World::new(if while_starting { "close-starting" } else { "close-running" }).with_hourly();
            let host = world.start();
            let (window, mut rt) = open(&host);
            world.engines.hold(while_starting);
            press(&mut rt, "automation/run-now");
            assert_eq!(host.job_error(window), None);
            drive(&host, "the start", |_| world.engines.starts().len() == 1);
            if !while_starting {
                drive(&host, "the run", runs_now);
            }
            drop(rt);
            host.close_window(window);
            assert!(host.core.borrow().windows.ids().is_empty());
            world.engines.hold(false);
            drive(&host, "the run", runs_now);
            rest(&host);
            assert!(runs_now(&host));

            world.inbox().finish(&only_run(&host), completed());
            world.pass(FOLLOW_EVERY);
            drive(&host, "the end", has_ended);
            assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
            assert_eq!(world.inbox().counts(), (1, 1, 1));
            assert_eq!(world.engines.starts(), [EnginePurpose::Interactive]);
        }
    }

    #[test]
    fn an_engine_that_starts_slowly_holds_up_neither_the_page_nor_any_lane() {
        let world = World::new("slow-start").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        world.engines.hold(true);
        press(&mut rt, "automation/run-now");
        drive(&host, "the start", |_| world.engines.starts().len() == 1);

        // The ledger takes a change, and the engine lane reads for the conversations.
        press(&mut rt, "automation/enabled");
        drive(&host, "the switch", |host| !host.automation_snapshot().unwrap().tasks[0].enabled);
        let read = Job::<AutomationScope>::on(LaneName::Engine, || Box::new(|_, _, _| Some(HostError::Interrupted)));
        host.core.borrow_mut().submit(read.asked_in(window)).unwrap();
        drive(&host, "the read", |host| host.job_error(window) == Some(HostError::Interrupted));
        assert_eq!((runs(&host).len(), world.engines.starts().len()), (0, 1), "the engine still starts");

        world.engines.hold(false);
        drive(&host, "the run", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
    }

    #[test]
    fn a_run_asked_for_under_an_earlier_account_does_not_start() {
        // The account changes while the engine starts, or once it is held and before the run is made.
        for ready in [false, true] {
            let world = World::new(&format!("account-{ready}")).with_hourly();
            let host = world.start();
            let (window, _rt) = open(&host);
            let run_now = || host.automation_action(window, AutomationAction::RunNow(hourly())).unwrap();
            let engine = host.core.borrow().server.engine().cloned().unwrap();
            if ready {
                run_now();
                drive(&host, "the first run", runs_now);
                world.inbox().finish(&only_run(&host), completed());
                world.pass(FOLLOW_EVERY);
                drive(&host, "its end", has_ended);
                rest(&host);
            }
            let before = (runs(&host), world.inbox().counts());
            world.engines.hold(!ready);
            run_now();
            let key = engine.key(EnginePurpose::Interactive).unwrap();
            let deadline = Instant::now() + PATIENCE;
            while world.engines.starts().is_empty()
                || ready && engine.registry().view(&key).unwrap().occupancy.leases == 0
            {
                assert!(Instant::now() < deadline, "the engine was not asked for");
                std::thread::sleep(Duration::from_millis(1));
            }

            let epoch = AccountEpoch::new(2);
            host.core.borrow_mut().account.set_epoch(epoch);
            engine.account_changed(epoch);
            world.engines.hold(false);
            rest(&host);
            assert_eq!((runs(&host), world.inbox().counts()), before, "ready: {ready}");
            assert_eq!(host.job_error(window), None, "an account that has gone reports nothing");
        }
    }

    // ── lost receipts ───────────────────────────────────────────────────────────────────────

    #[test]
    fn a_lost_receipt_and_a_crash_are_settled_by_the_original_ids_without_a_second_trigger() {
        for loss in [Loss::Stage, Loss::StageReceipt, Loss::SteerReceipt] {
            let world = World::new(&format!("lost-{loss:?}")).with_hourly();
            let host = world.start_for_schedule();
            world.inbox().lose(loss);
            world.clock.advance_millis(HOUR);
            drive(&host, "the run", |host| !runs(host).is_empty());
            let run = only_run(&host);
            assert!(!run.phase.is_terminal(), "{loss:?}: what is not known is not an end: {:?}", run.phase);
            let sent = world.inbox().counts();
            drop(host);

            // The engine answers again, and the start only looks.
            world.inbox().unreachable.store(0, Ordering::SeqCst);
            let host = world.start_for_schedule();
            assert_eq!(world.inbox().counts(), sent, "{loss:?}: a start sends nothing");
            let found = only_run(&host);
            assert_eq!((&found.run_id, &found.staged), (&run.run_id, &run.staged), "{loss:?}");
            for _ in 0..20 {
                host.on_system_wake();
                turn(&host);
            }
            rest(&host);
            let run = only_run(&host);
            if loss == Loss::Stage {
                assert_eq!(run.phase, RunPhase::Failed { reason: RunFailureReason::NotAdmitted });
                assert_eq!(world.inbox().counts(), (1, 0, 0), "it is not sent again");
                continue;
            }
            assert!(runs_now(&host), "{loss:?}: {:?}", run.phase);
            assert_eq!(world.inbox().counts(), (1, 1, 1), "{loss:?}: one execution");
            world.inbox().finish(&run, completed());
            world.pass(FOLLOW_EVERY);
            drive(&host, "the end", has_ended);
            assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
        }
    }

    #[test]
    fn every_way_a_run_ends_has_a_badge_of_its_own() {
        let ends = [
            (completed(), codepuppy_ui::Message::AutomationRunSucceeded),
            (TurnOutcome::Failed, codepuppy_ui::Message::AutomationRunFailed),
            (TurnOutcome::BlockedByModeration, codepuppy_ui::Message::AutomationRunBlocked),
            (TurnOutcome::Cancelled, codepuppy_ui::Message::AutomationRunCancelled),
        ];
        for (index, (outcome, label)) in ends.into_iter().enumerate() {
            let world = World::new(&format!("end-{index}")).with_hourly();
            let host = world.start();
            let (window, mut rt) = open(&host);
            press(&mut rt, "automation/run-now");
            drive(&host, "the run", runs_now);
            let running = codepuppy_ui::Message::AutomationRunRunning.key();
            assert_eq!(badge(&host, window, "automation/last-run"), Some(running));
            if outcome == TurnOutcome::Cancelled {
                press(&mut rt, "automation/cancel-run");
            } else {
                world.inbox().finish(&only_run(&host), outcome);
                world.pass(FOLLOW_EVERY);
            }
            drive(&host, "the end", has_ended);
            assert_eq!(badge(&host, window, "automation/last-run"), Some(label.key()));
            rest(&host);
            world.clock.advance_millis(HOUR / 2);
            drive(&host, "the idle stop", |_| world.engines.stops() == 1);
        }
    }

    // ── the first automation ────────────────────────────────────────────────────────────────

    #[test]
    fn a_first_automation_is_made_by_clicks_and_typing_and_runs_when_it_is_due() {
        let world = World::new("made-by-hand");
        let folder = std::env::temp_dir().join("cp-automation-made-by-hand-project");
        let file = folder.join("README.md");
        codepuppy_storage::write_durable(
            &file,
            b"a project",
            codepuppy_contracts::storage::Confidentiality::Ordinary,
            &crate::PlatformWriteHardening,
        )
        .unwrap();
        let host = world.start();
        let (window, mut rt) = open(&host);
        assert_eq!(host.automation_snapshot().unwrap().tasks, []);
        press(&mut rt, "automation/new-create");
        rest(&host);
        assert_eq!(host.automation_snapshot().unwrap().tasks, [], "without instructions there is no task");

        // The instructions are the message the window writes, in the folder it has open.
        host.set_surface(window, Surface::Workspace);
        type_into(&mut rt, "workspace/folder-input", folder.to_str().unwrap());
        press(&mut rt, "workspace/open-folder");
        drive(&host, "the folder", |host| host.chat(window).is_some());
        host.set_surface(window, Surface::Automations);
        press(&mut rt, "automation/new-write");
        assert_eq!(host.window(window).unwrap().surface, Surface::Conversation);
        type_into(&mut rt, feature_conversation::COMPOSER, "summarise ");
        for event in [Ime::Preedit(String::from("jin tian"), None, Vec::new()), Ime::Commit(String::from("今天的进展"))]
        {
            rt.ime(event);
            redraw(&mut rt);
        }
        host.set_surface(window, Surface::Automations);

        // The second schedule on offer is the daily one.
        press(&mut rt, "automation/new-schedule-choice#1");
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !host.automation_snapshot().unwrap().tasks.is_empty());
        let tasks = host.automation_snapshot().unwrap().tasks;
        assert_eq!((tasks.len(), tasks[0].prompt.as_str()), (1, "summarise 今天的进展"));
        assert_eq!((tasks[0].name.as_str(), tasks[0].enabled), ("summarise 今天的进展", true));
        assert_eq!(tasks[0].schedule, ScheduleSpec::Interval { every_minutes: 24 * 60 });
        assert_eq!(host.job_error(window), None);
        assert_eq!(host.selected_automation(window), Some(tasks[0].id.clone()), "the page shows the new task");
        assert_eq!(drawn(&mut rt, "automation/name").as_deref(), Some("summarise 今天的进展"));
        assert_eq!(host.draft(window), "", "the message became the task");
        press(&mut rt, "automation/new-create");
        rest(&host);
        assert_eq!(host.automation_snapshot().unwrap().tasks.len(), 1, "one press, one task");

        world.clock.advance_millis(24 * HOUR);
        drive(&host, "its run", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
        assert_eq!(only_run(&host).automation, tasks[0].id);
    }

    /// What is typed on the page itself becomes the task, before the message the window writes
    /// elsewhere, which stays as it is.
    #[test]
    fn an_automation_is_written_and_made_without_leaving_the_automations_page() {
        const FIELD: &str = "automation/new-instructions";
        let world = World::new("made-on-the-page");
        let host = world.start();
        let (window, mut rt) = open(&host);
        type_into(&mut rt, FIELD, "summarise ");
        for event in [Ime::Preedit(String::from("jin tian"), None, Vec::new()), Ime::Commit(String::from("今天的进展"))]
        {
            rt.ime(event);
            redraw(&mut rt);
        }
        let shown = |host: &DesktopHost| match host.page(window).unwrap().find(FIELD) {
            Some(Node::TextInput { value, editable, .. }) => (value.clone(), *editable),
            other => panic!("{other:?}"),
        };
        assert_eq!(shown(&host), (String::from("summarise 今天的进展"), true));
        press(&mut rt, "automation/new-schedule-choice#1");
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !host.automation_snapshot().unwrap().tasks.is_empty());
        let tasks = host.automation_snapshot().unwrap().tasks;
        assert_eq!((tasks.len(), tasks[0].prompt.as_str()), (1, "summarise 今天的进展"));
        assert_eq!(tasks[0].schedule, ScheduleSpec::Interval { every_minutes: 24 * 60 });
        assert_eq!(host.window(window).unwrap().surface, Surface::Automations, "the page was never left");
        assert_eq!(shown(&host).0, "", "what was typed became the task");
        redraw(&mut rt);
        press(&mut rt, "automation/new-create");
        rest(&host);
        assert_eq!(host.automation_snapshot().unwrap().tasks.len(), 1, "one press, one task");
    }

    /// The folder `name`, opened in `window` by typing its path.
    fn open_folder(host: &DesktopHost, window: WindowId, name: &str) -> CanonicalDirectory {
        let folder = std::env::temp_dir().join(name);
        codepuppy_storage::write_durable(
            &folder.join("README.md"),
            b"a project",
            codepuppy_contracts::storage::Confidentiality::Ordinary,
            &crate::PlatformWriteHardening,
        )
        .unwrap();
        host.workspace_action(window, WorkspaceAction::OpenDirectory { path: folder.to_str().unwrap().to_owned() })
            .unwrap();
        drive(host, "the folder", |host| host.chat(window).is_some_and(|chat| chat.directory.as_str().ends_with(name)));
        host.chat(window).unwrap().directory
    }

    /// AC-11: an automation belongs to the project it was made in. It runs there after the window went on to
    /// another one and the application was started again, in an engine that may write there; what the run asks
    /// while nobody listens is taken back although no window has that project open.
    #[test]
    fn an_automation_runs_in_the_project_it_was_made_in_wherever_the_window_went_since() {
        const FIELD: &str = "automation/new-instructions";
        let world = World::new("made-in-a-project");
        let host = world.start();
        let (window, mut rt) = open(&host);
        let project = open_folder(&host, window, "cp-automation-project-made-in");
        host.set_surface(window, Surface::Automations);
        type_into(&mut rt, FIELD, "summarise");
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !host.automation_snapshot().unwrap().tasks.is_empty());
        let other = open_folder(&host, window, "cp-automation-project-went-to");
        assert_ne!(project, other);
        rest(&host);
        let kept: serde_json::Value =
            serde_json::from_slice(world.disk.automations.lock().unwrap().as_deref().unwrap()).unwrap();
        assert_eq!(kept["tasks"][0]["workspaceDirectory"], project.as_str(), "{kept}");
        drop((rt, host));

        let host = world.start();
        let (window, _rt) = open(&host);
        rest(&host);
        assert_ne!(host.chat(window).map(|chat| chat.directory), Some(project.clone()));
        world.clock.advance_millis(HOUR);
        drive(&host, "its run", runs_now);
        assert_eq!(world.inbox().counts(), (1, 1, 1));
        let opened = world.inbox().opened.lock().unwrap().clone();
        assert_eq!(*world.inbox().projects.lock().unwrap(), [Some(project.clone())]);
        assert_eq!(opened.first(), Some(&(project.as_str().to_owned(), 0)), "before anything of the run was sent");
        assert!(opened.iter().all(|(folder, _)| folder == project.as_str()), "{opened:?}");

        let run = only_run(&host).staged.session_id;
        let form = format!(r#"{{ "id": "frm_1", "sessionID": "{}", "title": "?", "fields": [] }}"#, run.as_str());
        let asked = EngineElicitation { prompt: serde_json::from_str(&form).unwrap(), directory: Ok(project.clone()) };
        world.inbox().questions.lock().unwrap().push((project, asked));
        world.inbox().says.lock().unwrap().push_back(EngineLiveNotification::Connected);
        rest(&host);
        assert_eq!(*world.inbox().taken_back.lock().unwrap(), ["frm_1"]);
    }

    /// A run is not sent while it is open whether it may write in its project. One the engine will not open
    /// keeps nothing back: what the run may not do there it is told as any other turn is.
    #[test]
    fn a_run_waits_until_it_is_known_whether_its_project_is_open_to_the_engine() {
        const FIELD: &str = "automation/new-instructions";
        let world = World::new("project-unsure");
        let host = world.start();
        let (window, mut rt) = open(&host);
        let project = open_folder(&host, window, "cp-automation-project-unsure");
        host.set_surface(window, Surface::Automations);
        type_into(&mut rt, FIELD, "summarise");
        press(&mut rt, "automation/new-create");
        drive(&host, "the task", |host| !host.automation_snapshot().unwrap().tasks.is_empty());
        rest(&host);
        let answers = [DirectoryOpened::Unconfirmed, DirectoryOpened::Refused];
        world.inbox().fence.lock().unwrap().extend(answers);
        world.clock.advance_millis(HOUR);
        drive(&host, "the refusal", |host| host.job_error(window).is_some());
        rest(&host);
        assert_eq!((runs(&host).len(), world.inbox().counts()), (0, (0, 0, 0)));

        world.pass(RETRY_AFTER);
        drive(&host, "the run", runs_now);
        assert_eq!((runs(&host).len(), world.inbox().counts()), (1, (1, 1, 1)), "the slot was still due");
        assert_eq!(*world.inbox().projects.lock().unwrap(), [Some(project)]);
    }

    // ── changing and removing an automation ─────────────────────────────────────────────────

    #[test]
    fn an_automation_is_changed_on_its_page_and_what_was_typed_for_a_new_one_comes_back() {
        const FIELD: &str = "automation/new-instructions";
        let world = World::new("changed").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        let task = || host.automation_snapshot().unwrap().tasks[0].clone();
        let shown = || match host.page(window).unwrap().find(FIELD) {
            Some(Node::TextInput { value, .. }) => value.clone(),
            other => panic!("{other:?}"),
        };
        type_into(&mut rt, FIELD, "a new one");
        let before = task();

        // Left as it was, whatever was typed.
        press(&mut rt, "automation/edit");
        assert_eq!(shown(), "write the brief");
        type_into(&mut rt, FIELD, " twice");
        press(&mut rt, "automation/change-discard");
        assert_eq!((shown(), task()), (String::from("a new one"), before));

        // Both texts and the schedule are kept while the other is written.
        press(&mut rt, "automation/edit");
        type_into(&mut rt, FIELD, " in full");
        press(&mut rt, "automation/change-field-choice#0");
        assert_eq!(shown(), "brief");
        type_into(&mut rt, FIELD, "ing");
        press(&mut rt, "automation/change-schedule-choice#1");
        press(&mut rt, "automation/change-save");
        drive(&host, "the change", |host| host.automation_snapshot().unwrap().tasks[0].name == "briefing");
        rest(&host);
        let changed = task();
        assert_eq!((changed.id, changed.prompt.as_str()), (hourly(), "write the brief in full"));
        assert_eq!(changed.schedule, ScheduleSpec::Interval { every_minutes: 24 * 60 });
        assert_eq!((host.job_error(window), shown()), (None, String::from("a new one")));
        assert_eq!(drawn(&mut rt, "automation/name").as_deref(), Some("briefing"));

        // It runs as it is now, and only when it is due now.
        world.clock.advance_millis(HOUR);
        rest(&host);
        assert_eq!(runs(&host), []);
        world.clock.advance_millis(23 * HOUR);
        drive(&host, "its run", runs_now);
        assert_eq!(*world.inbox().prompts.lock().unwrap(), ["write the brief in full"]);
    }

    #[test]
    fn a_change_that_cannot_be_saved_stays_on_the_page() {
        let world = World::new("change-lost").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        press(&mut rt, "automation/edit");
        press(&mut rt, "automation/change-schedule-choice#2");
        host.automation_action(window, AutomationAction::Delete(AutomationId::new("other").unwrap())).unwrap();
        rest(&host);
        assert!(host.job_error(window).is_some(), "nothing was there to remove");
        let update = AutomationAction::Update {
            id: hourly(),
            name: String::new(),
            instructions: String::from("write"),
            schedule: 2,
        };
        host.automation_action(window, update).unwrap();
        rest(&host);
        assert!(host.job_error(window).is_some());
        assert!(host.page(window).unwrap().find("automation/change-save").is_some());
        assert_eq!(host.automation_snapshot().unwrap().tasks[0].name, "brief");
    }

    #[test]
    fn a_removed_automation_leaves_the_page_and_the_disk_and_its_run_is_stopped() {
        let world = World::new("removed").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        press(&mut rt, "automation/run-now");
        drive(&host, "the run", runs_now);
        let run = only_run(&host);
        press(&mut rt, "automation/edit");
        press(&mut rt, "automation/delete");
        drive(&host, "the removal", |host| host.automation_snapshot().unwrap().tasks.is_empty());
        assert_eq!(drawn(&mut rt, "automation/name"), None);
        assert_eq!((host.selected_automation(window), host.job_error(window)), (None, None));
        assert!(host.page(window).unwrap().find("automation/change-save").is_none());

        drive(&host, "the end of its run", |host| runs(host).is_empty());
        rest(&host);
        let ended = world.inbox().items.lock().unwrap().get(&run.staged.message_id).cloned();
        assert!(matches!(ended, Some(Item::Finished(TurnOutcome::Cancelled))), "{ended:?}");
        assert_eq!(unattended(&world), [""; 0]);
        let stored: serde_json::Value =
            serde_json::from_slice(world.disk.automations.lock().unwrap().as_deref().unwrap()).unwrap();
        assert_eq!((&stored["tasks"], &stored["runs"]), (&serde_json::json!([]), &serde_json::json!([])));

        // Nothing of it is ever due again, and its engine is not kept.
        world.clock.advance_millis(HOUR);
        drive(&host, "the idle stop", |_| world.engines.stops() == 1);
        rest(&host);
        assert_eq!((world.inbox().counts(), world.engines.starts().len()), ((1, 1, 1), 1));
    }

    // ── cloud jobs and reports ──────────────────────────────────────────────────────────────

    fn job(name: &str) -> CloudJobId {
        CloudJobId::new(name).unwrap()
    }

    #[test]
    fn a_cloud_job_of_the_run_shows_its_progress_and_its_end_and_the_report_reopens_without_a_rerun() {
        for (end, label) in [
            (CloudJobState::Completed, codepuppy_ui::Message::AutomationRunSucceeded),
            (CloudJobState::Failed, codepuppy_ui::Message::AutomationRunFailed),
        ] {
            let world = World::new(&format!("cloud-{end:?}")).with_hourly();
            let host = world.start();
            let (window, mut rt) = open(&host);
            press(&mut rt, "automation/run-now");
            drive(&host, "the run", runs_now);
            let run = only_run(&host);
            let tell = |state, steps| {
                let report = LinkedCloudJob { job: job("job_8"), state, steps };
                host.automation_cloud_job(&run.staged.session_id, report).unwrap();
            };
            world.cloud.accepts(job("job_8"));
            let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
            host.cloud_dispatch(&call).unwrap();
            tell(CloudJobState::Queued, None);
            world.inbox().finish(&run, completed());
            world.pass(FOLLOW_EVERY);
            rest(&host);
            assert!(runs_now(&host), "the turn is over, the job is not");
            let pending = codepuppy_ui::Message::AutomationRunPending.key();
            assert_eq!(badge(&host, window, "automation/cloud-0-status"), Some(pending));

            world.cloud.moves(job("job_8"), "running");
            tell(CloudJobState::Running, Some(CloudJobSteps { completed: 3, total: 5 }));
            rest(&host);
            let running = codepuppy_ui::Message::AutomationRunRunning.key();
            assert_eq!(badge(&host, window, "automation/cloud-0-status"), Some(running));
            assert_eq!(drawn(&mut rt, "automation/cloud-0-job").as_deref(), Some("job_8 · 3/5"));

            tell(end, Some(CloudJobSteps { completed: 5, total: 5 }));
            world.pass(FOLLOW_EVERY);
            drive(&host, "the end", has_ended);
            assert_eq!(badge(&host, window, "automation/cloud-0-status"), Some(label.key()));
            assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });

            rest(&host);
            let before = (world.inbox().counts(), world.inbox().probes.load(Ordering::SeqCst), only_run(&host));
            for button in ["automation/view-report", "automation/view-report", "automation/run-0-report"] {
                host.set_surface(window, Surface::Automations);
                press(&mut rt, button);
                assert_eq!(host.preview_pane(window).unwrap().current().unwrap().resource, report());
                assert!(host.shows(window, Surface::Workspace), "{button} shows the report");
            }
            rest(&host);
            let after = (world.inbox().counts(), world.inbox().probes.load(Ordering::SeqCst), only_run(&host));
            assert_eq!(after, before, "a report is read, never made again");
        }
    }

    #[test]
    fn a_run_waits_for_its_cloud_job_until_the_cloud_says_it_ended_with_no_window_open() {
        let world = World::new("cloud-followed").with_hourly();
        let host = world.start_for_schedule();
        world.clock.advance_millis(HOUR);
        drive(&host, "the run", runs_now);
        rest(&host);
        let run = only_run(&host);
        world.cloud.accepts(job("job_9"));
        let call = CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
        host.cloud_dispatch(&call).unwrap();
        let queued = LinkedCloudJob { job: job("job_9"), state: CloudJobState::Queued, steps: None };
        host.automation_cloud_job(&run.staged.session_id, queued).unwrap();
        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        rest(&host);
        assert!(runs_now(&host), "the turn is over, the job is not");

        let asked = world.cloud.asked();
        rest(&host);
        assert_eq!(world.cloud.asked(), asked, "the cloud was asked a moment ago");
        world.cloud.moves(job("job_9"), "running");
        world.pass(CLOUD_EVERY);
        drive(&host, "the progress", |host| only_run(host).cloud_jobs[0].state == CloudJobState::Running);
        assert!(runs_now(&host));
        world.cloud.moves(job("job_9"), "completed");
        world.pass(CLOUD_EVERY);
        drive(&host, "the end of the job", |host| only_run(host).cloud_jobs[0].state == CloudJobState::Completed);
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        assert_eq!(only_run(&host).phase, RunPhase::Succeeded { report: report() });
        assert_eq!(world.inbox().counts(), (1, 1, 1));

        rest(&host);
        let asked = world.cloud.asked();
        world.pass(CLOUD_EVERY);
        rest(&host);
        assert_eq!(world.cloud.asked(), asked, "nobody waits for a job any more");
    }

    #[test]
    fn a_cloud_job_whose_end_cannot_arrive_any_more_claims_no_state_and_a_strangers_job_is_no_ones() {
        let world = World::new("cloud-gone").with_hourly();
        let host = world.start();
        let (window, mut rt) = open(&host);
        press(&mut rt, "automation/run-now");
        drive(&host, "the run", runs_now);
        let run = only_run(&host);
        let running = |name: &str| LinkedCloudJob { job: job(name), state: CloudJobState::Running, steps: None };
        host.automation_cloud_job(&SessionId::new("ses_chat").unwrap(), running("job_1")).unwrap();
        // The cloud domain tracks no such job for the account that is signed in now.
        host.automation_cloud_job(&run.staged.session_id, running("job_2")).unwrap();
        rest(&host);
        assert_eq!(drawn(&mut rt, "automation/cloud-0-job").as_deref(), Some("job_2"));
        assert!(host.page(window).unwrap().find("automation/cloud-1").is_none());
        assert_eq!(badge(&host, window, "automation/cloud-0-status"), None);
        world.inbox().finish(&run, completed());
        world.pass(FOLLOW_EVERY);
        drive(&host, "the end", has_ended);
        assert_eq!(badge(&host, window, "automation/cloud-0-status"), None);
    }
}
