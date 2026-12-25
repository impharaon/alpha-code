//! Automations: the page of one automation (its runs, what it does, its settings) and the page a new one is
//! made on, as the released client has them, and what the sidebar lists of them.
//!
//! The pages render what they are given and decide nothing about schedules or runs. Showing the result of a
//! run is read-only: it names a run that ended and never starts the automation again.
#![forbid(unsafe_code)]

mod new;
mod plan;
mod side;
mod task;

use codepuppy_contracts::entities::{AutomationId, AutomationRunId, CloudJobId};
use codepuppy_ui::components::Status;
use codepuppy_ui::{ChoiceLabel, Command, Message, Node, Tone, UiIntent};

pub use new::{NewView, Reading};
pub use plan::{PlanPart, PlanView, Row, RowState, SettingsView};
pub use side::{SideList, SideView, TaskFilter, TaskRow};
pub use task::{CloudJobView, ContentView, DetailTab, RunRef, RunView, RunsView, TaskState, TaskView};

/// The text fields: the shell hands typed text to the one that has the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextInput {
    /// What a new automation is to do, and when.
    Sentence,
    Name,
    Prompt,
}

impl TextInput {
    pub const ALL: [Self; 3] = [Self::Sentence, Self::Name, Self::Prompt];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Sentence => "automation/sentence",
            Self::Name => "automation/name",
            Self::Prompt => "automation/prompt",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|input| input.key() == key)
    }

    /// Whether Return begins another line in it.
    pub const fn is_multiline(self) -> bool {
        !matches!(self, Self::Name)
    }
}

/// What the page of the automations shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub page: PageView,
}

/// What stands in the middle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageView {
    /// The automations are being read.
    Loading,
    /// They cannot be read.
    Unreadable,
    /// There are automations, and none of them is where the list looks.
    NoneHere(TaskFilter),
    New(Box<NewView>),
    Task(Box<TaskView>),
}

/// A switch, and whether what it was told last is still on its way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Toggle {
    pub is_on: bool,
    pub is_busy: bool,
}

/// A choice from a list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChoiceView {
    pub offered: Vec<String>,
    pub chosen: Option<usize>,
}

/// A press on the page, in the words of the automations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    Filter(TaskFilter),
    StartNew,
    CancelNew,
    UseTemplate(usize),
    /// Have a model read when the new automation runs and what it does.
    AskModel,
    Create,
    SetEnabled {
        id: AutomationId,
        enabled: bool,
    },
    RunNow(AutomationId),
    CancelRun(AutomationRunId),
    /// Show what a run that ended made; starts nothing.
    ShowResult(RunRef),
    /// Fetch the files of this job that the cloud did not hand over yet.
    FetchFiles(CloudJobId),
    /// Go to the chat of a run.
    OpenRunChat(AutomationRunId),
    ShowTab(DetailTab),
    ShowAllRuns,
    /// Save the name as it is typed.
    SaveName(AutomationId),
    /// Save the instructions as they are typed.
    SavePrompt(AutomationId),
    /// Change one setting of an automation, or of the new one (`None`).
    Set {
        id: Option<AutomationId>,
        setting: Setting,
    },
    /// Save again what was not saved.
    SaveAgain {
        id: AutomationId,
        row: Row,
    },
    SignIn,
    /// Remove the automation, and stop a run of it.
    Delete(AutomationId),
}

/// One setting. An index is one into what the page offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    When(PlanPart, usize),
    InCloud(bool),
    /// Choose the folder it works in.
    Project,
    Notify(bool),
    Limit(usize),
}

/// How a run stands: a dot and its word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standing {
    pub status: Status,
    pub word: Message,
}

pub fn view(props: &ViewProps) -> Node {
    let page = match &props.page {
        PageView::Loading => side::loading("automation/loading"),
        PageView::Unreadable => side::unreadable("automation/unreadable"),
        PageView::NoneHere(filter) => side::none_here(*filter),
        PageView::New(new) => new::view(new),
        PageView::Task(task) => task::view(task),
    };
    Node::Column { key: "automation/root", children: vec![page] }
}

/// What a press on what [`view`] drew from `props` means.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    if intent.command() == Some(Command::AutomationRunNow) {
        return match &props.page {
            PageView::Task(task) => Some(FeatureAction::RunNow(task.id.clone())),
            _ => None,
        };
    }
    match &props.page {
        PageView::New(new) => new::action(new, intent),
        PageView::Task(task) => task::action(task, intent),
        PageView::NoneHere(_) => side::action(intent),
        PageView::Loading | PageView::Unreadable => None,
    }
}

/// Something to know about an automation, over its numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remark {
    pub tone: Tone,
    pub words: ChoiceLabel,
}

#[cfg(test)]
mod tests;
