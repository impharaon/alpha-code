//! What a window does with the automations: which one it shows, what it writes, and which of its presses are
//! on their way. A setting is saved as it is chosen, and its row says what became of that.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use codepuppy_automation::{
    AutomationTask, CatchUpPolicy, Plan, SaidTime, ScheduleSpec, Summary, TaskEdit, TaskOptions, TaskSummary, limits,
    read_schedule,
};
use codepuppy_contracts::entities::{AutomationId, StagedPromptRef};
use codepuppy_contracts::system::SystemFailure;
use codepuppy_ui::ChoiceLabel;
use feature_automation::{DetailTab, PlanPart, Row, Setting, TaskFilter, TextInput};

use super::changes::{Making, Wish};
use super::*;
use crate::windows::PageTextField;

/// How long a row says that it was saved.
const SAVED_FOR: Duration = Duration::from_millis(1500);
/// Characters of what it does a new automation is named after.
const NAME_CHARS: usize = 24;

/// A press that is on its way. The control that made it waits as long.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    PauseAll,
    Login,
    Enable(AutomationId),
    Run(AutomationId),
    Stop(AutomationRunId),
    Remove(AutomationId),
    /// The change with this ticket.
    Save(u64),
    /// The new automation is made.
    Make,
    /// A model reads what the new automation is told.
    Ask,
}

impl Press {
    /// The press that `action` is, for one whose control waits until it is done. What makes, saves or asks
    /// something first looks whether there is anything to do, and begins its press itself.
    pub(super) fn of(action: &AutomationAction) -> Option<Self> {
        match action {
            AutomationAction::SetEnabled { id, .. } => Some(Self::Enable(id.clone())),
            AutomationAction::RunNow(id) => Some(Self::Run(id.clone())),
            AutomationAction::CancelRun(run) => Some(Self::Stop(run.clone())),
            AutomationAction::Delete(id) => Some(Self::Remove(id.clone())),
            _ => None,
        }
    }
}

/// What the user chose for an automation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    When(Plan),
    InCloud(bool),
    Project(CanonicalDirectory),
    Notify(bool),
    Limit(u16),
    Name(String),
    Prompt(String),
}

impl Change {
    const fn row(&self) -> Row {
        match self {
            Self::When(_) => Row::When,
            Self::InCloud(_) => Row::Place,
            Self::Project(_) => Row::Project,
            Self::Notify(_) => Row::Notify,
            Self::Limit(_) => Row::Limit,
            Self::Name(_) => Row::Name,
            Self::Prompt(_) => Row::Prompt,
        }
    }

    /// Whether the cloud hears of it when it keeps the automation.
    const fn is_told_to_the_cloud(&self) -> bool {
        matches!(self, Self::When(_) | Self::InCloud(_) | Self::Name(_) | Self::Prompt(_))
    }

    /// What it changes of the task. Where that runs is not of it.
    fn edit(&self) -> TaskEdit {
        let edit = TaskEdit::default();
        match self.clone() {
            Self::When(plan) => TaskEdit { schedule: plan.schedule(), ..edit },
            Self::InCloud(_) => edit,
            Self::Project(project) => TaskEdit { project: Some(project), ..edit },
            Self::Notify(notify) => TaskEdit { notify: Some(notify), ..edit },
            Self::Limit(minutes) => TaskEdit { max_minutes: Some(minutes), ..edit },
            Self::Name(name) => TaskEdit { name: Some(name), ..edit },
            Self::Prompt(prompt) => TaskEdit { prompt: Some(prompt), ..edit },
        }
    }
}

/// How saving went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Saving {
    UnderWay,
    Done(MonotonicInstant),
    Failed(HostError),
}

/// The last change of a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RowEdit {
    ticket: u64,
    pub(crate) change: Change,
    pub(crate) saving: Saving,
}

impl RowEdit {
    /// It was saved a while ago: the row is as the ledger has it.
    fn is_over(&self, now: MonotonicInstant) -> bool {
        matches!(self.saving, Saving::Done(at) if u128::from(now.saturating_elapsed_since(at)) >= SAVED_FOR.as_nanos())
    }
}

/// The page of one automation in a window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TaskPage {
    /// Whose it is.
    of: Option<AutomationId>,
    pub(crate) tab: DetailTab,
    /// Every run is listed.
    pub(crate) shows_all: bool,
    /// What is typed and not saved.
    pub(crate) name: Option<String>,
    pub(crate) prompt: Option<String>,
    rows: BTreeMap<Row, RowEdit>,
}

impl TaskPage {
    /// The rows that say something of their last change.
    pub(crate) fn rows(&self, now: MonotonicInstant) -> impl Iterator<Item = (Row, &RowEdit)> {
        self.rows.iter().filter(move |(_, edit)| !edit.is_over(now)).map(|(row, edit)| (*row, edit))
    }

    /// What is on its way or could not be saved of `row`: it shows that and not what the ledger has.
    pub(crate) fn chosen(&self, row: Row, now: MonotonicInstant) -> Option<&Change> {
        self.rows.get(&row).filter(|edit| !edit.is_over(now)).map(|edit| &edit.change)
    }

    fn typed(&mut self, row: Row) -> &mut Option<String> {
        if row == Row::Name { &mut self.name } else { &mut self.prompt }
    }

    /// The window has what it `left` again, unless it went to another page since. What was on its way then has
    /// come to its end where nobody saw it: the ledger says how.
    pub(super) fn take_back(&mut self, left: Self) {
        if self.of.is_none() {
            *self = left;
            self.rows.retain(|_, edit| edit.saving != Saving::UnderWay);
        }
    }

    /// The text of `row` is as the ledger has it.
    fn forget_typed(&mut self, row: Row) {
        *self.typed(row) = None;
        self.rows.remove(&row);
    }
}

/// What a model made of a sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelSaid {
    pub(crate) name: String,
    pub(crate) prompt: String,
    pub(crate) schedule: ScheduleSpec,
}

/// The automation a window is about to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NewTask {
    /// Every attempt to make it is for the same one, so that the cloud never has two of it.
    id: Option<AutomationId>,
    pub(crate) sentence: String,
    /// The schedule that was heard in it last, with the time that does not exist. What is chosen by hand stays
    /// as long as the sentence says the same.
    heard: Option<(ScheduleSpec, Option<String>)>,
    /// What a model made of a sentence, as long as that is still the one.
    pub(super) model: Option<(String, ModelSaid)>,
    /// The sentence a model reads now.
    pub(super) question: Option<Asked>,
    /// What was chosen by hand since a model was asked, which its answer leaves alone.
    pub(super) chosen: Vec<PlanPart>,
    pub(crate) plan: Plan,
    pub(crate) in_cloud: bool,
    /// `None` is the folder of the window's chat.
    pub(crate) project: Option<CanonicalDirectory>,
    pub(crate) notify: bool,
    pub(crate) failure: Option<ChoiceLabel>,
}

/// A sentence that a model reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Asked {
    pub(super) staged: StagedPromptRef,
    /// When it was last looked up, and when anybody last said that it goes on.
    pub(super) looked: MonotonicInstant,
    pub(super) heard: MonotonicInstant,
    /// It is being looked up.
    pub(super) is_looked_up: bool,
}

impl NewTask {
    /// The project it works in, in a window whose chat is in `folder`.
    pub(crate) fn project_in(&self, folder: Option<&CanonicalDirectory>) -> Option<CanonicalDirectory> {
        self.project.as_ref().or(folder).cloned()
    }

    /// As it was left. The model that read the sentence was ended meanwhile.
    pub(super) fn taken_back(self) -> Self {
        Self { question: None, ..self }
    }
}

impl Default for NewTask {
    fn default() -> Self {
        Self {
            id: None,
            sentence: String::new(),
            heard: None,
            model: None,
            question: None,
            chosen: Vec::new(),
            plan: Plan::default(),
            in_cloud: false,
            project: None,
            notify: true,
            failure: None,
        }
    }
}

impl NewTask {
    /// The sentence is `sentence` now. A time that does not exist is left open: nobody chooses one for the
    /// user.
    pub(super) fn hear(&mut self, sentence: String) {
        // What a model makes of another sentence helps nobody.
        self.question.take_if(|_| sentence != self.sentence);
        let said = read_schedule(&sentence);
        let impossible = match said.time {
            SaidTime::Impossible(words) => Some(words),
            SaidTime::Nothing | SaidTime::Known => None,
        };
        let heard = said.schedule.map(|schedule| (schedule, impossible));
        if let Some((schedule, impossible)) = heard.as_ref().filter(|_| heard != self.heard) {
            self.plan = Plan::of(schedule);
            self.plan.clock = self.plan.clock.filter(|_| impossible.is_none());
        }
        (self.heard, self.sentence, self.failure) = (heard, sentence, None);
    }

    /// What a model made of the sentence as it is now.
    pub(crate) fn model_said(&self) -> Option<&ModelSaid> {
        self.model.as_ref().filter(|(sentence, _)| *sentence == self.sentence).map(|(_, said)| said)
    }

    /// The name and the instructions of the automation it becomes. `templates` are those on offer, by name and
    /// sentence.
    fn task(&self, templates: impl IntoIterator<Item = (String, String)>, locale: Locale) -> (String, String) {
        if let Some(ModelSaid { name, prompt, .. }) = self.model_said() {
            return (name.clone(), prompt.clone());
        }
        let prompt = read_schedule(&self.sentence).prompt;
        let template = templates.into_iter().find(|(_, sentence)| *sentence == self.sentence).map(|(name, _)| name);
        let first: String = prompt.lines().next().unwrap_or_default().chars().take(NAME_CHARS).collect();
        let first = first.trim();
        let unnamed = || String::from(if locale == Locale::ZhCn { "未命名任务" } else { "Untitled automation" });
        let name = template.unwrap_or_else(|| if first.is_empty() { unnamed() } else { first.to_owned() });
        (name, prompt)
    }
}

/// What the page of a window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page<'a> {
    Unread,
    Unreadable,
    /// There are automations, and none of them is where the list looks.
    NoneHere,
    New,
    Task(&'a TaskSummary),
}

impl AutomationWindow {
    /// Where the list looks.
    pub(crate) const fn filter(&self) -> TaskFilter {
        self.filter
    }

    /// The new automation, once something of it was written or chosen.
    pub(crate) const fn new_automation(&self) -> Option<&NewTask> {
        self.new.as_ref()
    }

    pub(crate) const fn selected(&self) -> Option<&AutomationId> {
        self.selected.as_ref()
    }

    /// What the page shows: the new automation while one is written or there is no other, and otherwise the
    /// selected one, or the first of the list.
    pub(crate) fn shown<'a>(&self, view: &'a AutomationView) -> Page<'a> {
        let Some(Summary { tasks, .. }) = view.summary() else { return Page::Unreadable };
        if !view.is_read() {
            return Page::Unread;
        }
        if self.new.is_some() || tasks.is_empty() {
            return Page::New;
        }
        let is_listed = |task: &&TaskSummary| self.filter.has(task.is_in_cloud);
        let selected = tasks.iter().filter(is_listed).find(|task| Some(&task.id) == self.selected.as_ref());
        let first = || tasks.iter().find(is_listed);
        selected.or_else(first).map_or(Page::NoneHere, Page::Task)
    }

    /// The page of the automation `id`, as the window left it.
    pub(crate) fn page(&self, id: &AutomationId) -> Option<&TaskPage> {
        Some(&self.page).filter(|page| page.of.as_ref() == Some(id))
    }

    fn page_mut(&mut self, id: &AutomationId) -> &mut TaskPage {
        if self.page.of.as_ref() != Some(id) {
            self.page = TaskPage { of: Some(id.clone()), ..TaskPage::default() };
        }
        &mut self.page
    }

    /// Goes to the automation `id`; `is_listed` says whether the list has it now.
    fn select(&mut self, id: AutomationId, is_listed: bool) {
        if !is_listed {
            self.filter = TaskFilter::All;
        }
        (self.selected, self.new) = (Some(id), None);
    }

    /// Whether a model reads the sentence of the new automation, or is being asked to.
    pub(crate) fn asks_model(&self) -> bool {
        self.waits_for(&Press::Ask) || self.new.as_ref().is_some_and(|new| new.question.is_some())
    }

    pub(crate) fn waits_for(&self, press: &Press) -> bool {
        self.under_way.contains(press)
    }

    pub(super) fn begin(&mut self, press: Press) {
        self.under_way.push(press);
    }

    /// `press` came to its end. A change nobody heard of was not saved as far as anybody knows.
    fn end(&mut self, press: &Press) {
        self.under_way.retain(|other| other != press);
        if let Press::Save(ticket) = press
            && let Some(edit) = self.page.rows.values_mut().find(|edit| edit.ticket == *ticket)
            && edit.saving == Saving::UnderWay
        {
            edit.saving = Saving::Failed(HostError::OperationRefused(Message::CommonSaveFailed));
        }
    }

    /// The row of `change` says that it is being saved.
    fn save(&mut self, id: &AutomationId, change: Change, saving: Saving) -> u64 {
        self.tickets += 1;
        let ticket = self.tickets;
        self.page_mut(id).rows.insert(change.row(), RowEdit { ticket, change, saving });
        ticket
    }
}

/// `plan` with what stands at `index` of what a page offers for `part`.
fn planned(plan: &Plan, part: PlanPart, index: usize) -> Option<Plan> {
    let mut plan = plan.clone();
    match part {
        PlanPart::Repeat => plan.repeat = *plan.repeats().get(index)?,
        PlanPart::Weekday => plan.weekday = *Plan::weekdays().get(index)?,
        PlanPart::Day => plan.day = u8::try_from(index + 1).ok().filter(|day| *day <= 31)?,
        PlanPart::Every => plan.minutes = *plan.intervals().get(index)?,
        PlanPart::Clock => plan.clock = Some(*plan.clocks().get(index)?),
    }
    Some(plan)
}

/// Why something was not done, for the place it was asked for.
pub(super) fn words(error: &HostError) -> ChoiceLabel {
    status_binding::window_error(error).into()
}

/// `plan`, where `parts` are as in `own`.
pub(super) fn with_own(mut plan: Plan, own: &Plan, parts: &[PlanPart]) -> Plan {
    for part in parts {
        match part {
            PlanPart::Repeat => (plan.repeat, plan.other) = (own.repeat, own.other.clone().or(plan.other)),
            PlanPart::Weekday => plan.weekday = own.weekday,
            PlanPart::Day => plan.day = own.day,
            PlanPart::Every => plan.minutes = own.minutes,
            PlanPart::Clock => plan.clock = own.clock,
        }
    }
    plan
}

impl Own<'_, AutomationScope> {
    /// `press` of `window` came to its end, however it ended.
    pub(super) fn end_press(&mut self, window: Option<WindowId>, press: Option<&Press>) {
        let (Some(window), Some(press)) = (window, press) else { return };
        // The window may be gone, and what it asked for has ended all the same.
        self.changes.ended(window, press);
        if let Some(part) = self.window(window) {
            part.end(press);
        }
    }

    /// The change with `ticket` was saved, or not. A failure whose row is not there any more is returned.
    pub(super) fn saved(&mut self, window: WindowId, ticket: u64, result: Result<(), HostError>) -> Option<HostError> {
        let now = self.clock.monotonic();
        let part = self.window(window)?;
        let Some(edit) = part.page.rows.values_mut().find(|edit| edit.ticket == ticket) else { return result.err() };
        if let Err(error) = result {
            edit.saving = Saving::Failed(error);
            return None;
        }
        edit.saving = Saving::Done(now);
        let row = edit.change.row();
        if let Change::Name(saved) | Change::Prompt(saved) = &edit.change {
            let saved = saved.clone();
            // What was typed since is not saved yet.
            part.page.typed(row).take_if(|typed| typed.trim() == saved);
        }
        None
    }

    /// The new automation `id` of `window` is there, or could not be made. A failure nobody shows is returned.
    pub(super) fn made(
        &mut self,
        window: WindowId,
        id: AutomationId,
        result: Result<(), HostError>,
    ) -> Option<HostError> {
        let service = self.view.service();
        let is_made = service.is_some_and(|service| service.task(&id).is_some());
        let in_cloud = service.is_some_and(|service| service.cloud_place(&id).is_some());
        let part = self.window(window)?;
        if is_made {
            let is_listed = part.filter.has(in_cloud);
            part.select(id, is_listed);
            return result.err();
        }
        match (&mut part.new, result) {
            (Some(new), Err(error)) => new.failure = Some(words(&error)),
            (None, Err(error)) => return Some(error),
            (_, Ok(())) => {}
        }
        None
    }

    /// Keeps the opened report text `text` of `automation` while `window` (or another opener) stays open.
    pub(super) fn keep_report(
        &mut self,
        window: WindowId,
        automation: AutomationId,
        resource: PreviewResourceRef,
        text: String,
    ) {
        let Some(token) = self.window(window).map(|part| part.report_token(&resource)) else { return };
        self.reports.insert(resource, automation, token, text);
    }

    /// Records `window` as an additional holder of an already-cached report.
    pub(super) fn attach_report(&mut self, window: WindowId, resource: &PreviewResourceRef) {
        if let Some(token) = self.window(window).map(|part| part.report_token(resource)) {
            self.reports.attach(resource, token);
        }
    }

    /// Drops cached reports whose window closed, whose task was deleted, or whose run was pruned.
    pub(super) fn prune_reports(&mut self) {
        self.prune_cached_reports();
        for window in self.windows() {
            let Some((scope, part)) = self.both(window) else { continue };
            part.opened_reports.retain(|(resource, _)| scope.reports.contains_live(resource));
        }
    }

    /// No window shows the automation `id` any more.
    pub(super) fn left_by_all(&mut self, id: &AutomationId) {
        for window in self.windows() {
            if let Some(part) = self.window(window) {
                part.selected.take_if(|shown| shown == id);
                if part.page.of.as_ref() == Some(id) {
                    part.page = TaskPage::default();
                }
            }
        }
        self.prune_reports();
    }
}

impl HostCore {
    /// What the window writes for an automation and is keyed `key`, when its page has that field now.
    pub(in crate::application) fn automation_text(
        &self,
        window: WindowId,
        key: &str,
    ) -> Option<(PageTextField, String)> {
        self.windows.get(&window).filter(|state| state.shows(Surface::Automations))?;
        self.kept_automation_text(window, key)
    }

    /// [`Self::automation_text`], whether the window shows the automations or not.
    pub(in crate::application) fn kept_automation_text(
        &self,
        window: WindowId,
        key: &str,
    ) -> Option<(PageTextField, String)> {
        let input = TextInput::from_key(key)?;
        let part = self.windows.get(&window)?.parts.automation();
        let text = match (part.shown(self.automations()), input) {
            (Page::New, TextInput::Sentence) => part.new.as_ref().map(|new| new.sentence.clone()).unwrap_or_default(),
            (Page::Task(task), TextInput::Name) => {
                let typed = part.page(&task.id).and_then(|page| page.name.clone());
                typed.unwrap_or_else(|| task.name.clone())
            }
            (Page::Task(task), TextInput::Prompt) => {
                let typed = part.page(&task.id).and_then(|page| page.prompt.clone());
                let saved = || self.automations().service()?.task(&task.id).map(|task| task.prompt.clone());
                typed.or_else(saved)?
            }
            _ => return None,
        };
        Some((PageTextField::Automation(input), text))
    }

    /// `window` typed `text` into the field `input`.
    pub(in crate::application) fn type_automation(&mut self, window: WindowId, input: TextInput, text: String) {
        let shown = self.shown_automation(window);
        let mut own = self.own::<AutomationScope>();
        let Some(part) = own.window(window) else { return };
        let row = match input {
            TextInput::Sentence => return part.new_task().hear(text),
            TextInput::Name => Row::Name,
            TextInput::Prompt => Row::Prompt,
        };
        if let Some(id) = shown {
            let page = part.page_mut(&id);
            // What was wrong with the text before is not with this one.
            page.rows.remove(&row);
            *page.typed(row) = Some(text);
        }
    }

    /// The keyboard left the text keyed `key` of the automation `id` with `letters` composed in it. They are part of
    /// it now, and it is saved as any text that is left.
    pub(in crate::application) fn finish_automation_text(
        &mut self,
        window: WindowId,
        id: AutomationId,
        key: &str,
        letters: &str,
    ) {
        let task = self.automations().service().and_then(|service| service.task(&id));
        let text = task.zip(TextInput::from_key(key)).and_then(|(task, input)| match input {
            TextInput::Name => Some((Row::Name, input, task.name.clone())),
            TextInput::Prompt => Some((Row::Prompt, input, task.prompt.clone())),
            TextInput::Sentence => None,
        });
        // One that was removed takes nothing.
        let Some((row, input, saved)) = text else { return };
        let mut own = self.own::<AutomationScope>();
        let Some(part) = own.window(window) else { return };
        let typed = part.page_mut(&id).typed(row);
        let current = typed.take().unwrap_or(saved);
        *typed = Some(input::typed_in(PageTextField::Automation(input), current, letters));
        if let Err(error) = self.save_automation_text(window, id, row) {
            self.windows.tell(window, error);
        }
    }

    /// The automation the page of `window` shows.
    pub(in crate::application) fn shown_automation(&self, window: WindowId) -> Option<AutomationId> {
        match self.windows.get(&window)?.parts.automation().shown(self.automations()) {
            Page::Task(task) => Some(task.id.clone()),
            _ => None,
        }
    }

    /// `window` goes to the automation `id`; `None` leaves it where it is.
    pub(in crate::application) fn select_automation(&mut self, window: WindowId, id: Option<AutomationId>) {
        let Some(id) = id else { return };
        let in_cloud = self.automations().service().is_some_and(|service| service.cloud_place(&id).is_some());
        if let Some(part) = self.own::<AutomationScope>().window(window) {
            let is_listed = part.filter.has(in_cloud);
            part.select(id, is_listed);
        }
        self.windows.redraw(window);
    }

    /// Changes what `window` keeps of the automations.
    pub(super) fn on_automation_page(&mut self, window: WindowId, change: impl FnOnce(&mut AutomationWindow)) {
        if let Some(part) = self.own::<AutomationScope>().window(window) {
            change(part);
        }
    }

    /// Changes the page of the automation that `window` shows.
    pub(super) fn on_shown_page(&mut self, window: WindowId, change: impl FnOnce(&mut TaskPage)) {
        if let Some(id) = self.shown_automation(window) {
            self.on_automation_page(window, |part| change(part.page_mut(&id)));
        }
    }

    /// `window` makes no new automation after all. Without any other there is nothing to go back to here.
    pub(super) fn leave_new_automation(&mut self, window: WindowId) {
        self.on_automation_page(window, |part| part.new = None);
        let has_none = self.automations().service().is_none_or(|service| service.tasks().next().is_none());
        if has_none {
            self.switch_surface(window, Surface::Conversation);
        }
    }

    /// Whether `press` of `window` begins now; `false` while the same press is still on its way.
    pub(super) fn begins(&mut self, window: WindowId, press: &Press) -> Result<bool, HostError> {
        let mut own = self.own::<AutomationScope>();
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        if part.waits_for(press) {
            return Ok(false);
        }
        part.begin(press.clone());
        self.windows.redraw(window);
        Ok(true)
    }

    /// `begun` is how `press` of `window` began. One that did not is over.
    pub(super) fn has_begun(
        &mut self,
        window: WindowId,
        press: &Press,
        begun: Result<(), HostError>,
    ) -> Result<(), HostError> {
        if begun.is_err() {
            self.own::<AutomationScope>().end_press(Some(window), Some(press));
        }
        begun
    }

    /// Makes the automation `window` wrote.
    pub(super) fn make_automation(&mut self, window: WindowId) -> Result<(), HostError> {
        // An unreadable ledger takes no further automation.
        self.automations().readable()?;
        let minted =
            self.kernel.ids.mint_request_id().and_then(|id| AutomationId::new(format!("auto_{}", id.as_str())));
        let minted = minted.map_err(|_| HostError::RandomSource)?;
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let locale = state.summary.locale;
        let new = state.parts.automation().new.clone().unwrap_or_default();
        let id = new.id.clone().unwrap_or(minted);
        // Without a time there is nothing to make, and the page says so.
        let Some(schedule) = new.plan.schedule() else { return Ok(()) };
        let templates = automation_binding::templates(locale).map(|template| (template.name, template.sentence));
        let (name, prompt) = new.task(templates, locale);
        if prompt.trim().is_empty() {
            self.on_automation_page(window, |part| {
                part.new_task().failure = Some(Message::AutomationPromptBlank.into());
            });
            return Ok(());
        }
        let task = AutomationTask {
            id: id.clone(),
            name,
            prompt,
            enabled: true,
            schedule,
            catch_up: CatchUpPolicy::default(),
            anchor: self.kernel.clock.now_utc(),
            next_due: None,
        };
        let project = new.project_in(self.chat_folder(window));
        // 自动 stays None in the ledger and is resolved anew at every start; an explicit saved default is kept.
        let model = saved_default(&self.settings.shared_snapshot());
        let options = TaskOptions { notify: new.notify, model, ..TaskOptions::default() };
        self.on_automation_page(window, |part| part.new_task().failure = None);
        if !self.begins(window, &Press::Make)? {
            return Ok(());
        }
        self.on_automation_page(window, |part| part.new_task().id = Some(id.clone()));
        self.in_turn(window, Wish::Make(Box::new(Making { task, project, options, in_cloud: new.in_cloud })))
    }

    pub(super) fn make_where_it_starts(&mut self, window: WindowId, making: Making) -> Result<(), HostError> {
        let Making { task, project, options, in_cloud } = making;
        let id = task.id.clone();
        let begun = if in_cloud {
            self.make_in_cloud(window, task, project, options)
        } else {
            self.automation_job(AutomationJob {
                window: Some(window),
                press: Some(Press::Make),
                change: Box::new(move |host, ids, clock| host.create(task, project, options, ids, clock)),
                settled: Box::new(move |own, _, result| own.made(window, id, result.map_err(HostError::from))),
            })
        };
        self.has_begun(window, &Press::Make, begun).or_else(|error| {
            self.on_automation_page(window, |part| part.new_task().failure = Some(words(&error)));
            Ok(())
        })
    }

    /// `window` chose `setting` for the automation `id`, or for the new one.
    pub(super) fn set_automation(
        &mut self,
        window: WindowId,
        id: Option<AutomationId>,
        setting: Setting,
    ) -> Result<(), HostError> {
        if setting == Setting::Project {
            self.on_automation_page(window, |part| part.asks_folder = Some(id));
            return Ok(());
        }
        let Some(id) = id else {
            self.on_automation_page(window, |part| {
                let new = part.new_task();
                match setting {
                    Setting::When(part, index) => {
                        new.plan = planned(&new.plan, part, index).unwrap_or(new.plan.clone());
                        new.chosen.push(part);
                    }
                    Setting::InCloud(in_cloud) => new.in_cloud = in_cloud,
                    Setting::Notify(notify) => new.notify = notify,
                    Setting::Project | Setting::Limit(_) => {}
                }
                new.failure = None;
            });
            return Ok(());
        };
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let service = self.automations().service().filter(|service| service.task(&id).is_some());
        let service = service.ok_or(AutomationError::Domain(codepuppy_automation::DomainError::UnknownAutomation))?;
        let now = self.kernel.clock.monotonic();
        let shown = automation_binding::Settings::of(service, &id, state.parts.automation().page(&id), now);
        let change = match setting {
            Setting::When(part, index) => {
                planned(&shown.plan, part, index).filter(|plan| *plan != shown.plan).map(Change::When)
            }
            Setting::InCloud(in_cloud) => (in_cloud != shown.in_cloud).then_some(Change::InCloud(in_cloud)),
            Setting::Notify(notify) => Some(Change::Notify(notify)),
            Setting::Limit(index) => {
                let limit = limits(shown.max_minutes).get(index).copied();
                limit.filter(|limit| *limit != shown.max_minutes).map(Change::Limit)
            }
            Setting::Project => None,
        };
        change.map_or(Ok(()), |change| self.save_automation(window, id, change))
    }

    /// Saves the text of `row` as `window` typed it, when that is another one.
    pub(super) fn save_automation_text(
        &mut self,
        window: WindowId,
        id: AutomationId,
        row: Row,
    ) -> Result<(), HostError> {
        let task = self.automations().service().and_then(|service| service.task(&id));
        let task = task.ok_or(AutomationError::Domain(codepuppy_automation::DomainError::UnknownAutomation))?;
        let saved = if row == Row::Name { task.name.clone() } else { task.prompt.clone() };
        let mut own = self.own::<AutomationScope>();
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        let page = part.page_mut(&id);
        let Some(typed) = page.typed(row).as_ref().map(|typed| typed.trim().to_owned()) else { return Ok(()) };
        if typed == saved {
            page.forget_typed(row);
            return Ok(());
        }
        let (change, blank) = match row {
            Row::Name => (Change::Name(typed.clone()), Message::AutomationNameBlank),
            _ => (Change::Prompt(typed.clone()), Message::AutomationPromptBlank),
        };
        if typed.is_empty() {
            part.save(&id, change, Saving::Failed(HostError::OperationRefused(blank)));
            return Ok(());
        }
        self.save_automation(window, id, change)
    }

    /// Saves again what `row` could not save.
    pub(super) fn save_automation_again(
        &mut self,
        window: WindowId,
        id: AutomationId,
        row: Row,
    ) -> Result<(), HostError> {
        let now = self.kernel.clock.monotonic();
        let mut own = self.own::<AutomationScope>();
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        let change = part.page(&id).and_then(|page| page.chosen(row, now)).cloned();
        change.map_or(Ok(()), |change| self.save_automation(window, id, change))
    }

    /// Saves `change` of the automation `id`. Its row says how that goes, and why it did not.
    fn save_automation(&mut self, window: WindowId, id: AutomationId, change: Change) -> Result<(), HostError> {
        self.automations().readable()?;
        let mut own = self.own::<AutomationScope>();
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        let ticket = part.save(&id, change.clone(), Saving::UnderWay);
        // Every change has a ticket of its own, so the control that made one never waits.
        part.begin(Press::Save(ticket));
        if change.is_told_to_the_cloud() {
            return self.in_turn(window, Wish::Save { id, change, ticket });
        }
        self.save(window, id, change, ticket)
    }

    /// Saves the change `ticket` where the automation is kept now.
    pub(super) fn save(
        &mut self,
        window: WindowId,
        id: AutomationId,
        change: Change,
        ticket: u64,
    ) -> Result<(), HostError> {
        let press = Press::Save(ticket);
        let place = if change.is_told_to_the_cloud() { self.cloud_place_now(&id) } else { Ok(None) };
        let begun = match (&change, place) {
            (_, Err(error)) => Err(error),
            (Change::InCloud(true), Ok(None)) => self.move_to_cloud(window, id, ticket),
            (Change::InCloud(false), Ok(Some(place))) => self.move_home(window, id, place, ticket),
            (Change::When(_) | Change::Name(_) | Change::Prompt(_), Ok(Some(place))) => {
                self.change_in_cloud(window, id, place, change.edit(), ticket)
            }
            _ => self.automation_job(AutomationJob {
                window: Some(window),
                press: Some(press.clone()),
                change: Box::new(move |host, ids, clock| host.update(&id, change.edit(), ids, clock)),
                settled: Box::new(move |own, _, result| own.saved(window, ticket, result.map_err(HostError::from))),
            }),
        };
        let told = self
            .has_begun(window, &press, begun)
            .err()
            .and_then(|error| self.own::<AutomationScope>().saved(window, ticket, Err(error)));
        told.map_or(Ok(()), Err)
    }

    /// Opens the chat of `run`, which is one of its project.
    pub(super) fn open_run_chat(&mut self, window: WindowId, run: &AutomationRunId) -> Result<(), HostError> {
        let service = self.automations().service();
        let chat = service.and_then(|service| service.run(run)?.chat());
        let known = chat.map(|(session, project)| (session.clone(), project.clone()));
        let (session, project) = known.ok_or(AutomationError::Domain(codepuppy_automation::DomainError::UnknownRun))?;
        self.go_to_folder(window, project, Some(session));
        Ok(())
    }

    /// Has `window` work in `folder`, where the user went from the page, in the chat `session` or a new one.
    pub(super) fn go_to_folder(&mut self, window: WindowId, folder: CanonicalDirectory, session: Option<SessionId>) {
        let directory = Some(folder.as_str().to_owned());
        let route = DeepLinkRoute::OpenChat { directory, session_id: session, prompt: None };
        if let Some(state) = self.windows.get_mut(&window) {
            state.opening.push_back(Opening::Link { route, by_user: true });
        }
        self.open_waiting(window);
    }

    /// Has the windows that show automations drawn again when a run went on for another second or a row was
    /// saved a while ago. Also drops cached reports whose windows, tasks or runs are gone.
    pub(super) fn keep_automations_current(&mut self) {
        self.automation.prune_cached_reports();
        let (now, utc) = (self.kernel.clock.monotonic(), self.kernel.clock.now_utc());
        let counts = self.automations().has_unfinished().then(|| utc.epoch_millis() / 1000);
        for window in self.windows.ids() {
            let Some(state) = self.windows.get(&window) else { continue };
            let is_shown = state.shows(Surface::Automations);
            let mut own = self.own::<AutomationScope>();
            let Some((scope, part)) = own.both(window) else { continue };
            if !part.opened_reports.is_empty() {
                part.opened_reports.retain(|(resource, _)| scope.reports.contains_live(resource));
            }
            let rows = part.page.rows.len();
            part.page.rows.retain(|_, edit| !edit.is_over(now));
            let counted = std::mem::replace(&mut part.counted, counts);
            if is_shown && (counted != counts || part.page.rows.len() != rows) {
                self.windows.redraw(window);
            }
        }
    }
}

impl DesktopHost {
    /// For which automation `window` has the user choose a folder now; the inner `None` is the new one.
    pub(crate) fn take_project_question(&self, window: WindowId) -> Option<Option<AutomationId>> {
        self.core.borrow_mut().own::<AutomationScope>().window(window)?.asks_folder.take()
    }

    /// The dialog for the folder of `id` was closed: with a folder, without one, or it never came.
    pub(crate) fn project_chosen(
        &self,
        window: WindowId,
        id: Option<AutomationId>,
        chosen: Result<Option<PathBuf>, SystemFailure>,
    ) {
        let mut core = self.core.borrow_mut();
        let folder = match chosen {
            Ok(None) => return,
            Ok(Some(folder)) => CanonicalDirectory::new(folder.to_string_lossy()).map_err(|_| HostError::NoWorkspace),
            Err(_) => Err(HostError::OperationRefused(Message::AppOperationFailed)),
        };
        let done = folder.and_then(|folder| {
            let Some(id) = id else {
                core.on_automation_page(window, |part| part.new_task().project = Some(folder));
                return Ok(());
            };
            core.save_automation(window, id, Change::Project(folder))
        });
        if let Err(error) = done {
            core.windows.tell(window, error);
        }
        core.windows.redraw(window);
    }
}
