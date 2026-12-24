//! The sidebar: the automations with what is next for each, and what concerns all of them.

use codepuppy_contracts::entities::AutomationId;
use codepuppy_ui::components::{
    Align, Button, Divider, EmptyState, Glyph, IconButton, Ink, Item, Justify, Pressable, Segmented, Stack, Status,
    StatusMark, Switch, Text, TextSize,
};
use codepuppy_ui::{IconName, Message, Node, UiIntent, nodes};

use crate::{FeatureAction, Toggle};

const TASKS: &str = "automation/task";
const FILTER: &str = "automation/filter";
const PAUSE: &str = "automation/pause-all";
const NEW: &str = "automation/new";
const LOGIN: &str = "automation/login";
const ALLOW: &str = "automation/login-allow";
const NEW_HERE: &str = "automation/none-new";
const SHOW_ALL: &str = "automation/none-all";

/// Which automations the list has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TaskFilter {
    #[default]
    All,
    Local,
    Cloud,
}

impl TaskFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::Local, Self::Cloud];

    /// Whether an automation belongs in the list that the cloud starts, or this computer.
    pub const fn has(self, is_in_cloud: bool) -> bool {
        match self {
            Self::All => true,
            Self::Local => !is_in_cloud,
            Self::Cloud => is_in_cloud,
        }
    }

    const fn label(self) -> Message {
        match self {
            Self::All => Message::AutomationPlaceAll,
            Self::Local => Message::AutomationPlaceLocal,
            Self::Cloud => Message::AutomationPlaceCloud,
        }
    }
}

/// One automation of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRow {
    pub id: AutomationId,
    pub name: String,
    /// When it runs next, or what keeps it from running.
    pub detail: String,
    pub status: Status,
    pub is_in_cloud: bool,
    /// The page shows it.
    pub is_shown: bool,
}

/// The automations of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SideList {
    Loading,
    Unreadable,
    /// Those the filter leaves.
    Tasks(Vec<TaskRow>),
}

/// What the sidebar shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideView {
    pub list: SideList,
    /// Whether all are paused; `None` while there is none.
    pub paused: Option<Toggle>,
    pub filter: TaskFilter,
    /// How many there are, in the order of [`TaskFilter::ALL`].
    pub counts: [usize; 3],
    /// Whether the application starts when the user logs in; `None` for one that cannot.
    pub login: Option<Toggle>,
    /// The user has to allow that in the settings of the system.
    pub login_waits: bool,
}

pub(crate) fn loading(key: &'static str) -> Node {
    let words = Text::new(format!("{key}-words"), Message::CommonLoading).muted();
    Stack::column(key).padding([24, 16, 24, 16]).children(nodes![words]).into()
}

pub(crate) fn unreadable(key: &'static str) -> Node {
    EmptyState::new(key, Message::AutomationUnreadable).icon(IconName::CircleAlert).into()
}

/// There are automations, and none where the list looks.
pub(crate) fn none_here(filter: TaskFilter) -> Node {
    let (title, icon) = match filter {
        TaskFilter::Cloud => (Message::AutomationNoneCloud, IconName::Cloud),
        TaskFilter::All | TaskFilter::Local => (Message::AutomationNoneLocal, IconName::Clock),
    };
    let all = Button::new(SHOW_ALL, Message::AutomationShowAll).sm().press(SHOW_ALL);
    let new = Button::primary(NEW_HERE, Message::AutomationNew).sm().icon(IconName::Plus).press(NEW);
    let empty = EmptyState::new("automation/none-here", title).icon(icon).description(Message::AutomationNoneHint);
    empty.actions(nodes![all, new]).into()
}

fn row(index: usize, task: &TaskRow) -> Node {
    let key = |part: &str| format!("{TASKS}#{index}:{part}");
    let words = Stack::column(key("words")).gap(0).grow().children(nodes![
        Text::new(key("name"), task.name.clone()).medium().one_line(),
        Text::new(key("detail"), task.detail.clone()).size(TextSize::Caption).ink(Ink::Muted).one_line(),
    ]);
    let mut parts = nodes![StatusMark::new(key("status"), task.status.clone()).only(), words];
    if task.is_in_cloud {
        parts.push(Glyph::new(key("cloud"), IconName::Cloud).size(14).ink(Ink::Muted).into());
    }
    let label = format!("{} {}", task.name, task.detail);
    let row = Pressable::new(format!("{TASKS}#{index}"), label, parts).on(task.is_shown).wide().corner(8);
    row.padding([4, 8, 4, 8]).press((TASKS, index)).into()
}

pub(crate) fn view(side: &SideView) -> Node {
    let title = Text::new("automation/title", Message::NavAutomations).size(TextSize::Title).strong().heading(2);
    let pause = side.paused.map(|paused| {
        let (icon, label) = if paused.is_on {
            (IconName::Play, Message::AutomationResumeAll)
        } else {
            (IconName::Pause, Message::AutomationPauseAll)
        };
        IconButton::new(PAUSE, icon, label).busy(paused.is_busy).press(PAUSE).into()
    });
    let new = IconButton::new(NEW, IconName::Plus, Message::AutomationNew).press(NEW);
    let buttons = pause.into_iter().chain(nodes![new]).collect();
    let head = Stack::row("automation/side-head").one_line().align(Align::Center).justify(Justify::Between);
    let head = head
        .padding([10, 10, 10, 16])
        .children(nodes![title, Stack::row("automation/side-buttons").gap(2).one_line().children(buttons)]);
    let shown = TaskFilter::ALL.iter().position(|filter| *filter == side.filter);
    let filters = TaskFilter::ALL.iter().zip(side.counts).map(|(filter, count)| Item::new(filter.label()).count(count));
    let filter = Segmented::new(FILTER, Message::AutomationPlaceLabel, filters, shown).sm().wide();
    let filter = Stack::column("automation/side-filter").padding([0, 10, 8, 10]).children(nodes![filter]);
    let tasks = match &side.list {
        SideList::Loading => nodes![loading("automation/side-loading")],
        SideList::Unreadable => nodes![unreadable("automation/side-unreadable")],
        SideList::Tasks(tasks) if tasks.is_empty() => {
            nodes![EmptyState::new("automation/side-none", Message::AutomationNone).icon(IconName::Clock)]
        }
        SideList::Tasks(tasks) => tasks.iter().enumerate().map(|(index, task)| row(index, task)).collect(),
    };
    let tasks = Stack::column("automation/tasks").gap(2).grow().padding([0, 8, 8, 8]).children(tasks);
    let mut parts = nodes![head, filter, tasks];
    parts.extend(side.login.map(|login| foot(login, side.login_waits)));
    Stack::column("automation/side").gap(0).grow().children(parts).into()
}

/// Whether the application starts when the user logs in.
fn foot(login: Toggle, waits: bool) -> Node {
    let words = Text::new("automation/login-words", Message::AutomationLogin).size(TextSize::Small).secondary();
    let switch = Switch::bare(LOGIN, Message::AutomationLogin, login.is_on).busy(login.is_busy).press(LOGIN);
    let row = Stack::row("automation/login-row").one_line().align(Align::Center).justify(Justify::Between);
    let mut lines = nodes![row.children(nodes![words, switch])];
    if waits {
        let why = Text::new("automation/login-waits", Message::AutomationLoginWaits).size(TextSize::Caption).muted();
        let allow = Button::ghost(ALLOW, Message::AutomationLoginAllow).xs().press(ALLOW);
        let row = Stack::row("automation/login-allow-row").align(Align::Center).justify(Justify::Between);
        lines.push(row.children(nodes![why, allow]).into());
    }
    let lines = Stack::column("automation/login-lines").gap(4).padding([8, 16, 12, 16]).children(lines);
    Stack::column("automation/login-foot").gap(0).children(nodes![Divider::new("automation/login-line"), lines]).into()
}

pub(crate) fn action(side: &SideView, intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Choose { listbox: TASKS, index } => match &side.list {
            SideList::Tasks(tasks) => tasks.get(index).map(|task| FeatureAction::Select(task.id.clone())),
            SideList::Loading | SideList::Unreadable => None,
        },
        UiIntent::Choose { listbox: FILTER, index } => TaskFilter::ALL.get(index).copied().map(FeatureAction::Filter),
        UiIntent::Command(PAUSE) => side.paused.map(|paused| FeatureAction::SetPaused(!paused.is_on)),
        UiIntent::Command(NEW) => Some(FeatureAction::StartNew),
        UiIntent::Command(SHOW_ALL) => Some(FeatureAction::Filter(TaskFilter::All)),
        UiIntent::Command(LOGIN) => side.login.map(|login| FeatureAction::SetLogin(!login.is_on)),
        UiIntent::Command(ALLOW) => Some(FeatureAction::AllowLogin),
        _ => None,
    }
}
