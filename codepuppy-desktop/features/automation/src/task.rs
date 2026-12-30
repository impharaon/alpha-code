//! The page of one automation: how it stands, its runs, what it does and its settings.

use codepuppy_contracts::entities::{AutomationId, AutomationRunId, CloudJobId};
use codepuppy_ui::components::{
    Button, DataCell, DataColumn, DataTable, EntityDetailHeader, Glyph, IconButton, Ink, InlineNotice, KeyValueCard,
    LogoSize, Menu, MenuItem, SaveStatus, SettingGroup, Stack, Status, StatusMark, Switch, Tabs, Text, TextArea,
    TextField, TextSize, Tooltip,
};
use codepuppy_ui::{ChoiceLabel, IconName, Message, Node, UiIntent, nodes};

use crate::plan::{self, SettingsView};
use crate::run::{self, RunSheetView};
use crate::{FeatureAction, Remark, Row, Standing, TextInput, Toggle};

const ENABLED: &str = "automation/enabled";
const RUN: &str = "automation/run-now";
const STOP: &str = "automation/stop-run";
const DELETE: &str = "automation/delete";
const TAB: &str = "automation/tab";
const RESULT: &str = "automation/result";
const FETCH: &str = "automation/fetch";
const RUN_STOP: &str = "automation/run-stop";
const RUN_CHAT: &str = "automation/run-chat";
const RUN_AGAIN: &str = "automation/run-again";
const ALL_RUNS: &str = "automation/all-runs";
const NAME_DONE: &str = "automation/name-done";
const PROMPT_DONE: &str = "automation/prompt-done";

/// The panels of the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DetailTab {
    #[default]
    Runs,
    Content,
    Settings,
}

impl DetailTab {
    pub const ALL: [Self; 3] = [Self::Runs, Self::Content, Self::Settings];

    const fn label(self) -> Message {
        match self {
            Self::Runs => Message::AutomationHistoryLabel,
            Self::Content => Message::AutomationTabContent,
            Self::Settings => Message::AutomationTabSettings,
        }
    }
}

/// How an automation stands now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskState {
    Waiting,
    Paused,
    /// A run of it goes on.
    Running {
        run: AutomationRunId,
        status: Status,
        /// What it does, and for how long.
        words: String,
        /// It was told to stop.
        is_stopping: bool,
    },
    /// It is on its way out: its runs in the cloud end first.
    Removing,
}

/// A run, wherever it was made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunRef {
    Here(AutomationRunId),
    InCloud(CloudJobId),
}

/// A task in the cloud that a run started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudJobView {
    /// Its name with how far it is.
    pub words: String,
    /// `None` when nobody will ever say how it ended.
    pub standing: Option<Standing>,
}

/// One run of the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunView {
    /// `None` for a time that started none.
    pub run: Option<RunRef>,
    pub started: String,
    pub standing: Standing,
    pub time: String,
    /// What it answered, or why it did not.
    pub result: String,
    /// The tasks in the cloud it started.
    pub cloud_jobs: Vec<CloudJobView>,
    pub is_running: bool,
    pub has_result: bool,
    pub has_chat: bool,
    /// The cloud did not hand over all of its files yet: whether it is being asked for them now.
    pub fetches: Option<bool>,
}

/// The runs, the newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunsView {
    pub rows: Vec<RunView>,
    /// How many ended and how, under the table.
    pub counts: Option<String>,
    /// There are more than are listed.
    pub is_cut: bool,
}

/// The two texts of an automation as they are being typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentView {
    pub name: String,
    pub prompt: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskView {
    pub id: AutomationId,
    pub name: String,
    pub is_in_cloud: bool,
    pub state: TaskState,
    /// When it comes, in words.
    pub schedule: String,
    pub enabled: Toggle,
    /// A run is being started.
    pub is_starting: bool,
    pub remark: Option<Remark>,
    pub next_run: String,
    /// How many runs succeeded of those that ended; `None` while none has.
    pub succeeded: Option<String>,
    /// How long one takes; `None` while nobody knows.
    pub average: Option<String>,
    pub tab: DetailTab,
    pub runs: RunsView,
    pub content: ContentView,
    pub settings: SettingsView,
    /// The run that is looked at by itself.
    pub run: Option<Box<RunSheetView>>,
}

impl TaskView {
    pub(crate) const fn is_running(&self) -> bool {
        matches!(self.state, TaskState::Running { .. } | TaskState::Removing)
    }
}

fn head(task: &TaskView) -> Node {
    let icon = if task.is_in_cloud { IconName::Cloud } else { IconName::Clock };
    let mark = |status, words: ChoiceLabel| StatusMark::new("automation/state", status).label(words).pill();
    let badge = match &task.state {
        TaskState::Waiting => Vec::new(),
        TaskState::Paused => nodes![mark(Status::Idle, Message::AutomationPaused.into())],
        TaskState::Running { is_stopping: true, .. } | TaskState::Removing => {
            nodes![mark(Status::Running, Message::AutomationStopping.into())]
        }
        TaskState::Running { status, words, .. } => nodes![mark(status.clone(), words.clone().into())],
    };
    let fact = |key: &'static str, icon: IconName, words: ChoiceLabel| -> Node {
        let icon = Glyph::new(format!("{key}-icon"), icon).size(12).ink(Ink::Muted);
        let words = Text::new(key, words).size(TextSize::Caption).muted().one_line();
        Stack::row(format!("{key}-fact")).gap(4).one_line().children(nodes![icon, words]).into()
    };
    let (place_icon, place) = if task.is_in_cloud {
        (IconName::Cloud, Message::AutomationPlaceCloud)
    } else {
        (IconName::Monitor, Message::AutomationPlaceLocal)
    };
    let mut meta = vec![
        fact("automation/schedule", IconName::Clock, task.schedule.clone().into()),
        fact("automation/place-now", place_icon, place.into()),
    ];
    let project = task.settings.project.clone();
    meta.extend(project.map(|project| fact("automation/project-now", IconName::Folder, project.into())));
    let enabled = Switch::bare(ENABLED, Message::AutomationEnabledLabel, task.enabled.is_on);
    let enabled = enabled.busy(task.enabled.is_busy).press(ENABLED);
    let stops = match &task.state {
        TaskState::Running { is_stopping, .. } => Some(*is_stopping),
        TaskState::Removing => Some(true),
        TaskState::Waiting | TaskState::Paused => None,
    };
    let run: Node = if let Some(is_stopping) = stops {
        let label = if is_stopping { Message::AutomationStopping } else { Message::AutomationStopRun };
        Button::new(STOP, label).sm().icon(IconName::Square).busy(is_stopping).press(STOP).into()
    } else {
        let (label, hint) = if task.is_in_cloud {
            (Message::AutomationRunHere, Message::AutomationRunHereHint)
        } else {
            (Message::AutomationRunNow, Message::AutomationRunHint)
        };
        let run = Button::new(RUN, label).sm().icon(IconName::Play).busy(task.is_starting).press(RUN);
        Tooltip::new(run, hint).into()
    };
    let more = Menu::new(IconButton::new("automation/more", IconName::More, Message::AutomationMore).bordered())
        .item(MenuItem::new(Message::AutomationDelete).icon(IconName::Trash).danger().press(DELETE));
    EntityDetailHeader::new("automation/head", task.name.clone())
        .lead(nodes![Glyph::new("automation/icon", icon).size(20).framed(LogoSize::Large).quiet()])
        .badge(badge)
        .meta(meta)
        .actions(nodes![enabled, run, more])
        .into()
}

/// The three numbers under the head.
fn facts(task: &TaskView) -> Node {
    let has_runs = task.succeeded.is_some();
    let value = |key: &'static str, words: ChoiceLabel, note: Message| {
        let mut lines = nodes![Text::new(key, words).medium()];
        if has_runs {
            lines.push(Text::new(format!("{key}-note"), note).size(TextSize::Caption).muted().into());
        }
        nodes![Stack::column(format!("{key}-value")).gap(2).children(lines)]
    };
    let ended = task.succeeded.clone().map_or_else(|| Message::AutomationNeverRan.into(), ChoiceLabel::Text);
    let average = ChoiceLabel::Text(task.average.clone().unwrap_or_else(|| String::from("—")));
    let next = nodes![Text::new("automation/next-run", task.next_run.clone()).medium()];
    KeyValueCard::new("automation/facts")
        .item_with(Message::AutomationNextRunLabel, None::<Message>, next)
        .item_with(
            Message::AutomationEnded,
            None::<Message>,
            value("automation/ended", ended, Message::AutomationEndedNote),
        )
        .item_with(
            Message::AutomationAverage,
            None::<Message>,
            value("automation/average", average, Message::AutomationAverageNote),
        )
        .into()
}

fn run_row(task: &TaskView, index: usize, run: &RunView) -> [DataCell; 5] {
    let key = |part: &str| format!("automation/run-{index}-{part}");
    let status = StatusMark::new(key("status"), run.standing.status.clone()).label(run.standing.word);
    let mut result = nodes![Text::new(key("result"), run.result.clone()).one_line()];
    for (at, job) in run.cloud_jobs.iter().enumerate() {
        let words = Text::new(key(&format!("cloud-{at}")), job.words.clone()).size(TextSize::Caption).muted();
        let mark = job.standing.as_ref().map(|standing| {
            StatusMark::new(key(&format!("cloud-{at}-status")), standing.status.clone()).label(standing.word).into()
        });
        let line = Stack::row(key(&format!("cloud-{at}-row"))).gap(6);
        result.push(line.children(nodes![words].into_iter().chain(mark).collect()).into());
    }
    let mut menu = Menu::new(IconButton::new(key("menu"), IconName::More, Message::AutomationMore).sm());
    if run.is_running {
        let stop = MenuItem::new(Message::AutomationStopRun).icon(IconName::Square).danger();
        menu = menu.item(stop.press((RUN_STOP, index)));
    } else {
        if run.has_chat {
            let open = MenuItem::new(Message::AutomationOpenChat).icon(IconName::ArrowUpRight);
            menu = menu.item(open.press((RUN_CHAT, index))).separator();
        }
        let again = MenuItem::new(Message::AutomationRunAgain).icon(IconName::Play).press((RUN_AGAIN, index));
        menu = menu.item(again.blocked(task.is_running().then_some(Message::AutomationRunsNow)));
    }
    let show = Button::ghost(format!("{RESULT}#{index}"), Message::AutomationResultShow).xs().press((RESULT, index));
    let mut actions = Vec::new();
    if run.has_result {
        actions.push(show.into());
    }
    if let Some(is_busy) = run.fetches {
        let again = Button::ghost(format!("{FETCH}#{index}"), Message::CommonRetry).xs().press((FETCH, index));
        actions.push(again.busy(is_busy).into());
    }
    actions.push(menu.into());
    [
        DataCell::nodes(nodes![Text::new(key("started"), run.started.clone())]),
        DataCell::nodes(nodes![status]),
        DataCell::nodes(nodes![Text::new(key("time"), run.time.clone())]),
        DataCell::nodes(nodes![Stack::column(key("said")).gap(2).children(result)]),
        DataCell::nodes(actions),
    ]
}

fn runs(task: &TaskView) -> Node {
    let columns = [
        DataColumn::new(Message::AutomationColumnStarted).wide(112),
        DataColumn::new(Message::AutomationColumnStatus).wide(124),
        DataColumn::new(Message::AutomationColumnTime).end().wide(68),
        DataColumn::new(Message::AutomationColumnResult),
        DataColumn::new(Message::AutomationColumnActions).end().wide(124),
    ];
    let table = DataTable::new("automation/runs", Message::AutomationHistoryLabel, columns);
    let table = task.runs.rows.iter().enumerate().fold(table, |table, (at, run)| table.row(run_row(task, at, run)));
    let counts = task.runs.counts.clone().map_or_else(|| Message::AutomationNeverRan.into(), ChoiceLabel::Text);
    let all = Button::ghost(ALL_RUNS, Message::AutomationShowAll).xs().press(ALL_RUNS);
    let table = table.footer(counts);
    if task.runs.is_cut { table.footer_actions(nodes![all]).into() } else { table.into() }
}

fn content(task: &TaskView) -> Node {
    let state = |row: Row| task.settings.rows.iter().find(|state| state.row == row);
    let why = |row: Row| {
        let failed = state(row).filter(|state| state.status == SaveStatus::Error)?;
        Some(failed.why.clone().unwrap_or_else(|| Message::CommonSaveFailed.into()))
    };
    let name = TextField::new(TextInput::Name.key(), Message::AutomationName, task.content.name.clone());
    let prompt = TextArea::new(TextInput::Prompt.key(), Message::AutomationPrompt, task.content.prompt.clone()).rows(5);
    let is = |status| [Row::Name, Row::Prompt].into_iter().filter_map(state).any(|state| state.status == status);
    let saved = match (is(SaveStatus::Saving), is(SaveStatus::Saved)) {
        (true, _) => Some(Message::CommonSaving),
        (false, true) => Some(Message::CommonSaved),
        (false, false) => None,
    };
    let mut children =
        nodes![name.error(why(Row::Name)).commit(NAME_DONE), prompt.error(why(Row::Prompt)).commit(PROMPT_DONE),];
    children
        .extend(saved.map(|word| Text::new("automation/content-saved", word).size(TextSize::Caption).muted().into()));
    Stack::column("automation/content").gap(16).children(children).into()
}

pub(crate) fn view(task: &TaskView) -> Node {
    let mut children = nodes![head(task)];
    if let Some(remark) = &task.remark {
        children.push(InlineNotice::new("automation/remark", remark.tone, remark.words.clone()).into());
    }
    let chosen = DetailTab::ALL.iter().position(|tab| *tab == task.tab);
    let tabs = Tabs::new(TAB, Message::AutomationTabsLabel, DetailTab::ALL.map(DetailTab::label), chosen);
    let panel = match task.tab {
        DetailTab::Runs => runs(task),
        DetailTab::Content => content(task),
        DetailTab::Settings => {
            SettingGroup::new("automation/settings", None::<Message>).children(plan::rows(&task.settings, false)).into()
        }
    };
    children.extend(nodes![facts(task), Stack::column("automation/panel").gap(16).children(nodes![tabs, panel])]);
    children.extend(task.run.as_ref().map(|run| run::view(run, task)));
    Stack::column("automation/page").gap(20).children(children).into()
}

pub(crate) fn action(task: &TaskView, intent: UiIntent) -> Option<FeatureAction> {
    let id = || task.id.clone();
    let ran = |index: usize| task.runs.rows.get(index).and_then(|run| run.run.clone());
    let here = |index: usize| match ran(index) {
        Some(RunRef::Here(run)) => Some(run),
        _ => None,
    };
    match intent {
        UiIntent::Command(ENABLED) => Some(FeatureAction::SetEnabled { id: id(), enabled: !task.enabled.is_on }),
        UiIntent::Command(RUN) => Some(FeatureAction::RunNow(id())),
        UiIntent::Command(STOP) => match &task.state {
            TaskState::Running { run, .. } => Some(FeatureAction::CancelRun(run.clone())),
            _ => None,
        },
        UiIntent::Command(DELETE) => Some(FeatureAction::Delete(id())),
        UiIntent::Command(ALL_RUNS) => Some(FeatureAction::ShowAllRuns(id())),
        UiIntent::Command(NAME_DONE) => Some(FeatureAction::SaveName(id())),
        UiIntent::Command(PROMPT_DONE) => Some(FeatureAction::SavePrompt(id())),
        UiIntent::Choose { listbox: TAB, index } => {
            DetailTab::ALL.get(index).copied().map(|tab| FeatureAction::ShowTab(id(), tab))
        }
        UiIntent::Choose { listbox: RESULT, index } => ran(index).map(FeatureAction::ShowResult),
        UiIntent::Choose { listbox: FETCH, index } => match ran(index) {
            Some(RunRef::InCloud(job)) => Some(FeatureAction::FetchFiles(job)),
            _ => None,
        },
        UiIntent::Choose { listbox: RUN_STOP, index } => here(index).map(FeatureAction::CancelRun),
        UiIntent::Choose { listbox: RUN_CHAT, index } => here(index).map(FeatureAction::OpenRunChat),
        UiIntent::Choose { listbox: RUN_AGAIN, .. } => Some(FeatureAction::RunNow(id())),
        _ => {
            let of_run = task.run.as_ref().and_then(|run| run::action(run, task, intent));
            of_run.or_else(|| plan::action(&task.settings, Some(&task.id), intent))
        }
    }
}
