//! 快捷键: every command with its shortcut.

use codepuppy_ui::components::{Button, SettingGroup};
use codepuppy_ui::{Command, IconName, Message, Node, nodes};

use crate::full::{FeatureAction, ViewProps};

const KEYBINDS_RESET: &str = "settings.keybinds.reset";

/// Key of the row showing `command`'s shortcut.
const fn shortcut_row_key(command: Command) -> &'static str {
    match command {
        Command::SurfaceConversation => "settings/keybind-mode-chat",
        Command::SurfaceModels => "settings/keybind-mode-models",
        Command::SurfaceSettings => "settings/keybind-settings-open",
        Command::ModelPickerToggle => "settings/keybind-models-picker",
        Command::ConversationSend => "settings/keybind-send",
        Command::ConversationSendQueue => "settings/keybind-send-queue",
        Command::ConversationSendSteer => "settings/keybind-send-steer",
        Command::ConversationReconcile => "settings/keybind-reconcile",
        Command::ThemeToggle => "settings/keybind-theme",
        Command::SettingsRepair => "settings/keybind-repair",
        Command::WorkspaceChoose => "settings/keybind-workspace",
        Command::AccountSignIn => "settings/keybind-sign-in",
        Command::SurfaceCustomization => "settings/keybind-mode-extensions",
        Command::SurfaceAutomations => "settings/keybind-mode-automations",
        Command::ChatSearch => "settings/keybind-search",
        Command::SidebarToggle => "settings/keybind-sidebar-toggle",
        Command::RailToggle => "settings/keybind-rail-toggle",
        Command::SurfaceAccount => "settings/keybind-account-open",
        Command::ConversationStop => "settings/keybind-stop",
        Command::ApprovalAllowOnce => "settings/keybind-approval-allow-once",
        Command::ApprovalAllowAlways => "settings/keybind-approval-allow-always",
        Command::ApprovalDeny => "settings/keybind-approval-deny",
        Command::ApprovalDismiss => "settings/keybind-approval-dismiss",
        Command::AutomationRunNow => "settings/keybind-automation-run-now",
        Command::CustomizationRefresh => "settings/keybind-customization-refresh",
        Command::AccountSignOut => "settings/keybind-sign-out",
        Command::ModelsCustomAdd => "settings/keybind-models-custom-add",
        Command::WindowNew => "settings/keybind-window-new",
        Command::SessionNew => "settings/keybind-session-new",
        Command::GoBack => "settings/keybind-go-back",
        Command::GoForward => "settings/keybind-go-forward",
        Command::ZoomReset => "settings/keybind-zoom-reset",
        Command::ZoomIn => "settings/keybind-zoom-in",
        Command::ZoomOut => "settings/keybind-zoom-out",
        Command::FullScreen => "settings/keybind-full-screen",
    }
}

pub(super) fn contents() -> Vec<Message> {
    vec![Message::SettingsKeybindsLabel]
}

pub(super) fn head(props: &ViewProps) -> Vec<Node> {
    if props.settings.is_none() {
        return Vec::new();
    }
    let reset = Button::ghost("settings/keybinds-reset", Message::SettingsKeybindsReset).sm().icon(IconName::Undo);
    nodes![reset.press(KEYBINDS_RESET).enabled(props.shortcuts.has_overrides())]
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    if props.settings.is_none() {
        return Vec::new();
    }
    let shortcuts = &props.shortcuts;
    let mut nodes = Vec::new();
    if !shortcuts.invalid.is_empty() {
        nodes.push(Node::Alert { key: "settings/keybinds-invalid", message: Message::SettingsKeybindsInvalid.key() });
    }
    if !shortcuts.conflicts.is_empty() {
        nodes.push(Node::Alert { key: "settings/keybinds-conflict", message: Message::SettingsKeybindsConflict.key() });
    }
    if shortcuts.invalid.is_empty() && shortcuts.conflicts.is_empty() {
        nodes.push(Node::Notice { key: "settings/keybinds-valid", message: Message::SettingsKeybindsValid.key() });
    }
    // Each row is a read-only field named by the command, showing its chord.
    let rows: Vec<Node> = shortcuts
        .rows
        .iter()
        .map(|row| Node::TextInput {
            key: shortcut_row_key(row.command),
            label_message: row.command.label().key(),
            value: row.chord.clone(),
            placeholder_message: Message::SettingsKeybindUnbound.key(),
            editable: false,
        })
        .collect();
    nodes.push(Node::VirtualList {
        key: "settings/keybinds",
        label_message: Message::SettingsKeybindsLabel.key(),
        total_count: rows.len(),
        viewport_start: 0,
        items: rows,
    });
    nodes![SettingGroup::new("settings/shortcuts", None::<Message>).padded().children(nodes)]
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    let can_reset = id == KEYBINDS_RESET && props.settings.is_some() && props.shortcuts.has_overrides();
    can_reset.then_some(FeatureAction::ResetKeybinds)
}
