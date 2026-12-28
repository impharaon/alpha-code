//! The pages of the settings, one file each: the cards of the page ([`SettingGroup`]) with a row
//! ([`SettingRow`]) for everything that can be set, and what a press on one of its controls asks for. The
//! page around them, and what holds for all of them, is [`crate::full`].
//!
//! A new row goes into the file of its page: into `cards`, into `contents` for the search, and into
//! `command` or `choose` for its press. One that says itself how its last change went is drawn with
//! [`ViewProps::saving`], stands in `saving_rows`, and its action names it in [`FeatureAction::row`].
//!
//! [`SettingGroup`]: codepuppy_ui::components::SettingGroup
//! [`SettingRow`]: codepuppy_ui::components::SettingRow

mod appearance;
mod diagnostics;
mod general;
mod memory;
mod notifications;
mod runtimes;
mod shortcuts;
mod storage;
mod tools;

pub use diagnostics::{ProblemView, StartedView};
pub use general::GeneralToggle;
pub(crate) use general::{FOLLOWUP_KEY, FONT_SIZE_KEY, LANGUAGE_KEY, OPEN_FILES_WITH_KEY};
pub use memory::{
    MEMORY_INJECT_KEY, MEMORY_LIMIT_KEY, MEMORY_MAX_ITEMS, MemoryCounts, MemoryDraftView, MemoryListView,
    MemoryRowView, MemoryScopeView, MemoryView, first_waiting_memory,
};
pub use notifications::{AlertKind, Told};
pub use runtimes::{ComponentAction, ComponentId, ComponentState, ComponentView, VersionView};
pub(crate) use shortcuts::listed_commands;
pub use shortcuts::{ShortcutProblem, ShortcutRecording, shortcut_field_key, shortcut_taken_by};
pub use storage::StorageView;
pub use tools::{CAPABILITY_CLASHES, NO_OS_SANDBOX};

use codepuppy_ui::{Message, Node, UiIntent};

use crate::full::{FeatureAction, ViewProps};

/// Names the pages in the intent of their entries ([`SettingsSectionTab::intent`]).
pub(crate) const TABS_KEY: &str = "settings/tabs";

/// The controls whose rows say how their last change went, always in the same order.
pub(crate) fn saving_rows() -> impl Iterator<Item = &'static str> {
    general::saving_rows()
        .chain(notifications::saving_rows())
        .chain(shortcuts::saving_rows())
        .chain(memory::saving_rows())
}

/// One page of the settings, in the order of the sidebar. The account and the models are pages of their own
/// features.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsSectionTab {
    #[default]
    General,
    Appearance,
    Notifications,
    Keybinds,
    Tools,
    Memory,
    Runtimes,
    Diagnostics,
}

impl SettingsSectionTab {
    pub const ALL: [SettingsSectionTab; 8] = [
        SettingsSectionTab::General,
        SettingsSectionTab::Appearance,
        SettingsSectionTab::Notifications,
        SettingsSectionTab::Keybinds,
        SettingsSectionTab::Tools,
        SettingsSectionTab::Memory,
        SettingsSectionTab::Runtimes,
        SettingsSectionTab::Diagnostics,
    ];

    /// The name of the page.
    pub const fn message(self) -> Message {
        match self {
            Self::General => Message::SettingsTabGeneral,
            Self::Appearance => Message::SettingsTabAppearance,
            Self::Notifications => Message::SettingsTabNotifications,
            Self::Keybinds => Message::SettingsTabKeybinds,
            Self::Tools => Message::SettingsTabTools,
            Self::Memory => Message::SettingsTabMemory,
            Self::Runtimes => Message::SettingsTabRuntimes,
            Self::Diagnostics => Message::SettingsTabDiagnostics,
        }
    }

    /// What can be set in it, for a search to find it by.
    pub fn contents(self) -> Vec<Message> {
        match self {
            Self::General => general::contents(),
            Self::Appearance => appearance::contents(),
            Self::Notifications => notifications::contents(),
            Self::Keybinds => shortcuts::contents(),
            Self::Tools => tools::contents(),
            Self::Memory => memory::contents(),
            Self::Runtimes => runtimes::contents(),
            Self::Diagnostics => diagnostics::contents(),
        }
    }

    /// What a press on the entry of this page asks for. The sidebar of the window has the entries.
    pub fn intent(self) -> UiIntent {
        let index = Self::ALL.iter().position(|section| *section == self).unwrap_or_default();
        UiIntent::Choose { listbox: TABS_KEY, index }
    }

    /// Key of the entry of this page.
    pub const fn tab_key(self) -> &'static str {
        match self {
            Self::General => "settings/tab-general",
            Self::Appearance => "settings/tab-appearance",
            Self::Notifications => "settings/tab-notifications",
            Self::Keybinds => "settings/tab-keybinds",
            Self::Tools => "settings/tab-tools",
            Self::Memory => "settings/tab-memory",
            Self::Runtimes => "settings/tab-runtimes",
            Self::Diagnostics => "settings/tab-diagnostics",
        }
    }

    /// Key of the page.
    pub const fn section_key(self) -> &'static str {
        match self {
            Self::General => "settings/section-general",
            Self::Appearance => "settings/section-appearance",
            Self::Notifications => "settings/section-notifications",
            Self::Keybinds => "settings/section-keybinds",
            Self::Tools => "settings/section-tools",
            Self::Memory => "settings/section-memory",
            Self::Runtimes => "settings/section-runtimes",
            Self::Diagnostics => "settings/section-diagnostics",
        }
    }

    /// The buttons at the right of the title.
    pub(crate) fn head(self, props: &ViewProps) -> Vec<Node> {
        match self {
            Self::Keybinds => shortcuts::head(props),
            Self::Tools => tools::head(props),
            _ => Vec::new(),
        }
    }

    /// The cards of the page; none while what they show is not read.
    pub(crate) fn cards(self, props: &ViewProps) -> Vec<Node> {
        match self {
            Self::General => general::cards(props),
            Self::Appearance => appearance::cards(props),
            Self::Notifications => notifications::cards(props),
            Self::Keybinds => shortcuts::cards(props),
            Self::Tools => tools::cards(props),
            Self::Memory => memory::cards(props),
            Self::Runtimes => runtimes::cards(props),
            Self::Diagnostics => diagnostics::cards(props),
        }
    }

    /// What the button or the switch with the command `id` asks for, when this page has it and it can be
    /// pressed.
    pub(crate) fn command(self, props: &ViewProps, id: &str) -> Option<FeatureAction> {
        match self {
            Self::General => general::command(props, id),
            Self::Notifications => notifications::command(props, id),
            Self::Keybinds => shortcuts::command(props, id),
            Self::Tools => tools::command(props, id),
            Self::Memory => memory::command(props, id),
            Self::Appearance => None,
            Self::Runtimes => runtimes::command(id),
            Self::Diagnostics => diagnostics::command(props, id),
        }
    }

    /// What the choice at `index` of `list` asks for, when this page has the list and it can be chosen.
    pub(crate) fn choose(self, props: &ViewProps, list: &str, index: usize) -> Option<FeatureAction> {
        match self {
            Self::General => general::choose(props, list, index),
            Self::Appearance => appearance::choose(list, index),
            Self::Notifications => notifications::choose(props, list, index),
            Self::Tools => tools::choose(props, list, index),
            Self::Memory => memory::choose(props, list, index),
            Self::Keybinds => shortcuts::choose(props, list, index),
            Self::Runtimes => runtimes::choose(props, list, index),
            Self::Diagnostics => diagnostics::choose(props, list, index),
        }
    }
}
