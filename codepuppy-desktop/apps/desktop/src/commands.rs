//! Commands: each closed [`Command`] (from a keybind or a menu) mapped to the typed action of the
//! page or domain it addresses. Adding a command adds one row here; nothing else dispatches it.

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_ui::Command;
use feature_conversation::{ApprovalAnswer, FeatureAction as ConversationAction};
use feature_models::{FeatureAction as ModelsAction, PickerAction};
use feature_settings::FeatureAction as SettingsAction;

use crate::navigation::Surface;

/// Where a command goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandRoute {
    /// Switch the window to a page.
    Navigate(Surface),
    Conversation(ConversationAction),
    Models(ModelsAction),
    Picker(PickerAction),
    Settings(SettingsAction),
    /// Flip the window's own theme against the system appearance it last drew.
    ToggleTheme,
    /// Run the automation the window has selected now.
    RunSelectedAutomation,
    /// Begin a sign-in with the region the account page offers now.
    SignIn,
    /// Sign out the account the window showed.
    SignOut,
    /// The command's domain is not connected in this build: it is refused by name.
    NotConnected,
}

/// The route of `command`.
pub const fn route(command: Command) -> CommandRoute {
    match command {
        Command::SurfaceConversation => CommandRoute::Navigate(Surface::Conversation),
        Command::SurfaceModels => CommandRoute::Navigate(Surface::Models),
        Command::SurfaceSettings => CommandRoute::Navigate(Surface::Settings),
        Command::SurfaceCustomization => CommandRoute::Navigate(Surface::Customization),
        Command::SurfaceAutomations => CommandRoute::Navigate(Surface::Automations),
        Command::SurfaceAccount => CommandRoute::Navigate(Surface::Account),
        Command::SurfaceWorkspace => CommandRoute::Navigate(Surface::Workspace),
        Command::ConversationStop => CommandRoute::Conversation(ConversationAction::Stop),
        Command::ApprovalAllowOnce => {
            CommandRoute::Conversation(ConversationAction::AnswerApproval(ApprovalAnswer::AllowOnce))
        }
        Command::ApprovalAllowAlways => {
            CommandRoute::Conversation(ConversationAction::AnswerApproval(ApprovalAnswer::AllowAlways))
        }
        Command::ApprovalDeny => CommandRoute::Conversation(ConversationAction::AnswerApproval(ApprovalAnswer::Deny)),
        Command::AutomationRunNow => CommandRoute::RunSelectedAutomation,
        Command::ModelsCustomAdd => CommandRoute::Picker(PickerAction::AddCustomProvider),
        Command::ThemeToggle => CommandRoute::ToggleTheme,
        Command::ModelPickerToggle => CommandRoute::Models(ModelsAction::TogglePicker),
        Command::ConversationSend => CommandRoute::Models(ModelsAction::Send),
        Command::ConversationSendQueue => CommandRoute::Models(ModelsAction::SendWith(PromptDelivery::Queue)),
        Command::ConversationSendSteer => CommandRoute::Models(ModelsAction::SendWith(PromptDelivery::Steer)),
        Command::ConversationReconcile => CommandRoute::Models(ModelsAction::Reconcile),
        Command::SettingsRepair => CommandRoute::Settings(SettingsAction::Repair),
        Command::AccountSignIn => CommandRoute::SignIn,
        Command::AccountSignOut => CommandRoute::SignOut,
        Command::WorkspaceChoose | Command::ApprovalDismiss | Command::CustomizationRefresh => {
            CommandRoute::NotConnected
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_surface_has_exactly_one_navigation_command() {
        let targets: Vec<Surface> = Command::ALL
            .into_iter()
            .filter_map(|command| match route(command) {
                CommandRoute::Navigate(surface) => Some(surface),
                _ => None,
            })
            .collect();
        for surface in Surface::ALL {
            assert_eq!(targets.iter().filter(|target| **target == surface).count(), 1, "{surface:?}");
        }
    }

    #[test]
    fn unconnected_commands_are_refused_by_name_and_sends_keep_their_delivery() {
        for command in [Command::WorkspaceChoose, Command::ApprovalDismiss, Command::CustomizationRefresh] {
            assert_eq!(route(command), CommandRoute::NotConnected);
        }
        assert_eq!(
            route(Command::ConversationSendSteer),
            CommandRoute::Models(ModelsAction::SendWith(PromptDelivery::Steer))
        );
    }
}
