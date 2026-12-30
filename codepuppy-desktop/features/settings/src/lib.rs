//! The settings. They show the committed preferences and the document's health and emit field intents; the
//! settings domain alone merges, validates, commits and repairs them.
//!
//! [`view`] draws one page over [`ViewProps`]: a title over cards ([`codepuppy_ui::components::SettingGroup`])
//! with a row ([`codepuppy_ui::components::SettingRow`]) for everything that can be set. Every page has a file
//! of its own in `sections`. [`intent_action`] maps a rendered control to its [`FeatureAction`]. The model of
//! new chats stands on the page of the models, which `feature-models` draws.
#![forbid(unsafe_code)]

pub mod allowed;
mod full;
mod sections;
pub mod tool_rules;

pub use full::{
    CapabilityDocumentStatus, CapabilityDocumentView, CapabilityProblemView, ClashView, EditorChoice, FeatureAction,
    RowSave, SavedRuleView, SettingsTextField, ViewProps, intent_action, view,
};
pub use sections::{
    AlertKind, CAPABILITY_CLASHES, ComponentAction, ComponentId, ComponentState, ComponentView, GeneralToggle,
    MEMORY_INJECT_KEY, MEMORY_LIMIT_KEY, MEMORY_MAX_ITEMS, MemoryCounts, MemoryDraftView, MemoryListView,
    MemoryRowView, MemoryScopeView, MemoryView, NO_OS_SANDBOX, ProblemView, SettingsSectionTab, ShortcutProblem,
    ShortcutRecording, StartedView, StorageView, Told, VersionView, first_waiting_memory, shortcut_field_key,
    shortcut_taken_by,
};

/// Font sizes offered by the page: every size the document accepts.
pub const FONT_SIZES: std::ops::RangeInclusive<u32> = 8..=72;

/// The state of the preferences document as the settings domain classified it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentHealth {
    /// It could not be read: nothing of it can be shown.
    Unread,
    /// Valid, or absent (defaults in effect, nothing written yet).
    Healthy,
    /// The document parses but its `ui` section is invalid; other sections are kept.
    UiInvalid,
    /// The document cannot be parsed.
    Corrupt,
}
