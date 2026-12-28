//! Commands: each closed [`Command`] (from a keybind or a menu) mapped to the typed action of the
//! page or domain it addresses. Adding a command adds one row here; nothing else dispatches it.

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_ui::{Column, Command, DrawnFor};
use codepuppy_workspace::ZoomStep;
use feature_conversation::{ApprovalAnswer, FeatureAction as ConversationAction};
use feature_customization::FeatureAction as CustomizationAction;
use feature_models::{FeatureAction as ModelsAction, PickerAction};
use feature_settings::FeatureAction as SettingsAction;
use feature_workspace::FeatureAction as WorkspaceAction;

use crate::navigation::{Surface, TrailStep};

/// Where a command goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandRoute {
    /// Switch the window to a page.
    Navigate(Surface),
    /// Open a column beside the page, or close it.
    ToggleColumn(Column),
    /// Open the search over everything.
    Search,
    Conversation(ConversationAction),
    Models(ModelsAction),
    Picker(PickerAction),
    /// Go to the page of the providers with the dialog that adds an endpoint of the user.
    AddEndpoint,
    Settings(SettingsAction),
    Workspace(WorkspaceAction),
    Customization(CustomizationAction),
    /// Flip the window's own theme against the system appearance it last drew.
    ToggleTheme,
    /// Run the automation the window has selected now.
    RunSelectedAutomation,
    /// Begin a sign-in with the region the account page offers now.
    SignIn,
    /// Sign out the account the window showed.
    SignOut,
    /// Collapse the approval bar of the window, or show what it collapsed again. Answers nothing.
    CollapseApproval,
    /// Open another window of the same host, in the language and theme of the one that asked.
    NewWindow,
    /// Go to a new chat in the folder the window is in.
    NewChat,
    /// Go along the chats the window was in.
    Trail(TrailStep),
    /// Draw every window larger or smaller.
    Zoom(ZoomStep),
    /// Take the window full screen, or bring it back.
    FullScreen,
    /// Look for a newer release of the application.
    CheckForUpdates,
    ExportLogs,
    /// Quit the application and open it again.
    Relaunch,
    /// Copy the chats into the folder of the backups.
    BackUpChats,
    ExportChats,
    OpenBackups,
    /// Ask how much of what this computer keeps is to be cleared.
    ClearData,
    /// Read how the application is removed.
    UninstallHelp,
    /// Read the licences of what is in the application.
    Licences,
    About,
}

impl CommandRoute {
    /// What of the window it was asked for in it counts for.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::Conversation(action) => action.depends_on(),
            Self::Models(action) => action.depends_on(),
            Self::Picker(action) => action.depends_on(),
            Self::Settings(action) => action.depends_on(),
            Self::Workspace(action) => action.depends_on(),
            Self::Customization(action) => action.depends_on(),
            Self::RunSelectedAutomation | Self::SignOut => &[DrawnFor::Account],
            Self::BackUpChats | Self::ExportChats | Self::OpenBackups | Self::ClearData | Self::UninstallHelp => &[],
            Self::Navigate(_) | Self::ToggleColumn(_) | Self::Search | Self::AddEndpoint | Self::ToggleTheme => &[],
            Self::SignIn | Self::CollapseApproval | Self::NewWindow | Self::NewChat | Self::Trail(_) => &[],
            Self::Zoom(_) | Self::FullScreen | Self::CheckForUpdates | Self::ExportLogs | Self::Relaunch => &[],
            Self::Licences | Self::About => &[],
        }
    }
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
        Command::ChatSearch => CommandRoute::Search,
        Command::SidebarToggle => CommandRoute::ToggleColumn(Column::Sidebar),
        Command::RailToggle => CommandRoute::ToggleColumn(Column::Rail),
        Command::ConversationStop => CommandRoute::Conversation(ConversationAction::Stop),
        Command::ApprovalAllowOnce => {
            CommandRoute::Conversation(ConversationAction::AnswerApproval(ApprovalAnswer::AllowOnce))
        }
        Command::ApprovalAllowAlways => {
            CommandRoute::Conversation(ConversationAction::AnswerApproval(ApprovalAnswer::AllowAlways))
        }
        Command::ApprovalDeny => CommandRoute::Conversation(ConversationAction::AnswerApproval(ApprovalAnswer::Deny)),
        Command::AutomationRunNow => CommandRoute::RunSelectedAutomation,
        Command::ModelsCustomAdd => CommandRoute::AddEndpoint,
        Command::ThemeToggle => CommandRoute::ToggleTheme,
        Command::ModelPickerToggle => CommandRoute::Models(ModelsAction::TogglePicker),
        Command::ConversationSend => CommandRoute::Models(ModelsAction::Send),
        Command::ConversationSendQueue => CommandRoute::Models(ModelsAction::SendWith(PromptDelivery::Queue)),
        Command::ConversationSendSteer => CommandRoute::Models(ModelsAction::SendWith(PromptDelivery::Steer)),
        Command::ConversationReconcile => CommandRoute::Models(ModelsAction::Reconcile),
        Command::SettingsRepair => CommandRoute::Settings(SettingsAction::Repair),
        Command::AccountSignIn => CommandRoute::SignIn,
        Command::AccountSignOut => CommandRoute::SignOut,
        Command::WorkspaceChoose => CommandRoute::Workspace(WorkspaceAction::ChooseDirectory),
        Command::CustomizationRefresh => CommandRoute::Customization(CustomizationAction::RefreshCatalog),
        Command::ApprovalDismiss => CommandRoute::CollapseApproval,
        Command::WindowNew => CommandRoute::NewWindow,
        Command::SessionNew => CommandRoute::NewChat,
        Command::GoBack => CommandRoute::Trail(TrailStep::Back),
        Command::GoForward => CommandRoute::Trail(TrailStep::Forward),
        Command::ZoomReset => CommandRoute::Zoom(ZoomStep::Reset),
        Command::ZoomIn => CommandRoute::Zoom(ZoomStep::In),
        Command::ZoomOut => CommandRoute::Zoom(ZoomStep::Out),
        Command::FullScreen => CommandRoute::FullScreen,
        Command::CheckForUpdates => CommandRoute::CheckForUpdates,
        Command::ExportLogs => CommandRoute::ExportLogs,
        Command::Relaunch => CommandRoute::Relaunch,
        Command::BackUpChats => CommandRoute::BackUpChats,
        Command::ExportChats => CommandRoute::ExportChats,
        Command::OpenBackups => CommandRoute::OpenBackups,
        Command::ClearData => CommandRoute::ClearData,
        Command::UninstallHelp => CommandRoute::UninstallHelp,
        Command::Licences => CommandRoute::Licences,
        Command::About => CommandRoute::About,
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
                // The workspace stands in the rail.
                CommandRoute::ToggleColumn(Column::Rail) => Some(Surface::Workspace),
                _ => None,
            })
            .collect();
        for surface in Surface::ALL {
            assert_eq!(targets.iter().filter(|target| **target == surface).count(), 1, "{surface:?}");
        }
    }

    #[test]
    fn page_commands_run_the_action_of_their_page_and_sends_keep_their_delivery() {
        assert_eq!(route(Command::WorkspaceChoose), CommandRoute::Workspace(WorkspaceAction::ChooseDirectory));
        assert_eq!(
            route(Command::CustomizationRefresh),
            CommandRoute::Customization(CustomizationAction::RefreshCatalog)
        );
        assert_eq!(route(Command::ApprovalDismiss), CommandRoute::CollapseApproval);
        assert_eq!(
            route(Command::ConversationSendSteer),
            CommandRoute::Models(ModelsAction::SendWith(PromptDelivery::Steer))
        );
    }
}
