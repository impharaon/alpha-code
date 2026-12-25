//! What the sidebar lists of the automations: which there are, with what is next for each.

use codepuppy_contracts::entities::AutomationId;
use codepuppy_ui::Message;
use codepuppy_ui::components::Status;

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
    pub filter: TaskFilter,
    /// How many there are, in the order of [`TaskFilter::ALL`].
    pub counts: [usize; 3],
}
