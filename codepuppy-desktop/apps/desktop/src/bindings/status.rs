//! Status bar binding: a second read-only consumer of the models and settings projections. It
//! reads the published snapshots as they are, decides nothing and holds no handle that could
//! change either domain.

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::CodePuppySettings;
use codepuppy_models::Snapshot as ModelsSnapshot;
use codepuppy_settings::Snapshot as SettingsSnapshot;
use codepuppy_ui::{Message, Node};

pub const FOLLOWUP_KEY: &str = "app/status-followup";
pub const MODELS_KEY: &str = "app/status-models";

/// What the status bar shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusSummary {
    /// The committed follow-up delivery, or the default while no valid preference is readable.
    pub followup: PromptDelivery,
    /// The models domain's send verdict as a message: ready, or why sending is blocked.
    pub models: Message,
}

pub fn summary(models: &ModelsSnapshot, settings: &SettingsSnapshot) -> StatusSummary {
    let followup = settings
        .ui
        .as_ref()
        .map_or_else(|| CodePuppySettings::default().general.followup, |ui| ui.value.general.followup);
    let models = models.send_block.map_or(Message::StatusReady, Message::send_block);
    StatusSummary { followup, models }
}

pub fn view(summary: &StatusSummary) -> Node {
    Node::Column {
        key: "app/status",
        children: vec![
            Node::Notice { key: FOLLOWUP_KEY, message: Message::status_followup(summary.followup).key() },
            Node::Notice { key: MODELS_KEY, message: summary.models.key() },
        ],
    }
}
