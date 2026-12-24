//! Settings page. It shows the committed preferences and the document's health and emits field
//! intents; the settings domain alone merges, validates, commits and repairs them. The theme is
//! a per-window choice the shell owns; it is shown here but never written to the document.
//!
//! [`view`] draws the page over [`ViewProps`]: nine sections covering every preference group, the
//! manual service endpoints, the memory projection, the capability document and the clears of stored
//! data; [`intent_action`] maps a rendered control to its [`FeatureAction`].
#![forbid(unsafe_code)]

use codepuppy_contracts::models::SelectedInvalidReason;
use codepuppy_ui::{Message, Node};

mod full;

pub use full::{
    AlertKind, CapabilityDocumentStatus, CapabilityDocumentView, CapabilityProblemView, EndpointKind, FeatureAction,
    FontSlot, GeneralToggle, MEMORY_MAX_ITEMS, MemoryCandidateView, MemoryProjectionStatus, MemoryProjectionView,
    NO_OS_SANDBOX, SAVED_RULES, SavedRuleView, SettingsSectionTab, SettingsTextField, ViewProps, intent_action, view,
};

/// Font sizes offered by the page: every size the document accepts.
pub const FONT_SIZES: std::ops::RangeInclusive<u32> = 8..=72;

/// Command id of the auto-save switch.
pub const AUTO_SAVE_COMMAND: &str = "settings.auto-save";

/// The state of the preferences document as the settings domain classified it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentHealth {
    /// Not read yet.
    Loading,
    /// Valid, or absent (defaults in effect, nothing written yet).
    Healthy,
    /// The document parses but its `ui` section is invalid; other sections are kept.
    UiInvalid,
    /// The document cannot be parsed.
    Corrupt,
}

/// A model the new-chat default may name, as the models domain lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOption {
    /// `provider/model`, the persisted form.
    pub reference: String,
    pub name: String,
    /// Why it cannot be used now, as the model picker and a refused send say it; `None` when it can.
    pub unavailable: Option<SelectedInvalidReason>,
}

fn health_notice(health: DocumentHealth) -> Option<Node> {
    let message = match health {
        DocumentHealth::Loading | DocumentHealth::Healthy => return None,
        DocumentHealth::UiInvalid => Message::SettingsHealthUiInvalid,
        DocumentHealth::Corrupt => Message::SettingsHealthCorrupt,
    };
    Some(Node::Alert { key: "settings/health", message: message.key() })
}
