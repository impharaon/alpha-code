//! What the sidebar lists of the automations: which there are, with what is next for each, and what concerns
//! all of them. And the page while there is nothing else to show.

use codepuppy_contracts::entities::AutomationId;
use codepuppy_ui::components::{Button, EmptyState, Stack, Status, Text};
use codepuppy_ui::{IconName, Message, Node, UiIntent, nodes};

use crate::{FeatureAction, Toggle};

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

    pub const fn label(self) -> Message {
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
    let new = Button::primary(NEW_HERE, Message::AutomationNew).sm().icon(IconName::Plus).press(NEW_HERE);
    let empty = EmptyState::new("automation/none-here", title).icon(icon).description(Message::AutomationNoneHint);
    empty.actions(nodes![all, new]).into()
}

pub(crate) fn action(intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Command(NEW_HERE) => Some(FeatureAction::StartNew),
        UiIntent::Command(SHOW_ALL) => Some(FeatureAction::Filter(TaskFilter::All)),
        _ => None,
    }
}
