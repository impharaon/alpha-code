//! Status bar binding: a second read-only consumer of the models and settings projections. It
//! reads the published snapshots as they are, decides nothing and holds no handle that could
//! change either domain.

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::CodePuppySettings;
use codepuppy_models::Snapshot as ModelsSnapshot;
use codepuppy_settings::Snapshot as SettingsSnapshot;
use codepuppy_ui::{Message, Node};

use crate::application::HostError;
use crate::application::automation_host::AutomationError;

pub const FOLLOWUP_KEY: &str = "app/status-followup";
pub const MODELS_KEY: &str = "app/status-models";
/// Why the window's last press, or the work it queued, failed.
pub const WINDOW_ERROR_KEY: &str = "app/window-error";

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

/// The catalogue message closest to why a window's press failed.
fn window_error(error: &HostError) -> Message {
    use codepuppy_preview::DomainError as PreviewError;
    use codepuppy_session::ControlFailure;
    use codepuppy_settings::DomainError as SettingsError;
    use codepuppy_workspace::DomainError as WorkspaceError;
    match error {
        HostError::OperationRefused(message) => *message,
        HostError::Control(ControlFailure::EngineOffline) | HostError::Automation(AutomationError::EngineOffline) => {
            Message::ConversationEngineOffline
        }
        HostError::Busy(_) | HostError::CustomProvidersNotSaved(_) | HostError::Customization(_) => {
            Message::SettingsErrorWriteFailed
        }
        HostError::Settings(SettingsError::Write(code)) => Message::settings_error(*code),
        HostError::Settings(SettingsError::DocumentCorrupt) | HostError::CustomProvidersUnreadable => {
            Message::SettingsErrorReadFailed
        }
        // A folder that cannot be opened leaves the window where it was: another one has to be chosen.
        HostError::NoWorkspace | HostError::Workspace(WorkspaceError::Identity(_)) => Message::WorkspaceChoose,
        HostError::PromptRefused(error) => Message::send_rejected(*error),
        HostError::MemoryUnavailable => Message::SettingsMemoryUnavailable,
        HostError::Preview(PreviewError::NotAuthorised) => Message::WorkspacePreviewNotAuthorised,
        HostError::Preview(_) => Message::WorkspacePreviewFailed,
        _ => Message::AutomationRunFailed,
    }
}

/// The status bar of one window: the shared summary, and the window's own failure while it has one.
pub fn view(summary: &StatusSummary, failure: Option<&HostError>) -> Node {
    let mut children = vec![
        Node::Notice { key: FOLLOWUP_KEY, message: Message::status_followup(summary.followup).key() },
        Node::Notice { key: MODELS_KEY, message: summary.models.key() },
    ];
    children.extend(failure.map(|error| Node::Alert { key: WINDOW_ERROR_KEY, message: window_error(error).key() }));
    Node::Column { key: "app/status", children }
}

#[cfg(test)]
mod tests {
    use codepuppy_contracts::settings::SettingsWriteError;
    use codepuppy_settings::DomainError as SettingsError;

    use super::*;

    #[test]
    fn a_refusal_shows_the_text_its_use_case_chose_and_a_settings_failure_its_own() {
        let refused = HostError::OperationRefused(Message::WorkspaceAuthorizationRequired);
        assert_eq!(window_error(&refused), Message::WorkspaceAuthorizationRequired);
        let conflict = HostError::from(SettingsError::Write(SettingsWriteError::RevisionConflict));
        assert_eq!(window_error(&conflict), Message::SettingsErrorRevisionConflict);
        assert_eq!(window_error(&SettingsError::DocumentCorrupt.into()), Message::SettingsErrorReadFailed);
    }
}
