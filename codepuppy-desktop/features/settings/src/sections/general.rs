//! 常规: how the application behaves.

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::GeneralSettings;
use codepuppy_ui::components::{Button, Segmented, SettingGroup, SettingRow};
use codepuppy_ui::{Message, Node, nodes};

use crate::full::{FeatureAction, SettingsTextField, ViewProps, text_field};

const FOLLOWUP_KEY: &str = "settings/followup";
const OPEN_FILES_WITH_APPLY: &str = "settings.open-files-with.apply";
const OPEN_FILES_WITH_RESET: &str = "settings.open-files-with.reset";
const FOLLOWUPS: [PromptDelivery; 2] = [PromptDelivery::Queue, PromptDelivery::Steer];

/// An on/off field of the general group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GeneralToggle {
    ShowCustomAgents,
    ReleaseNotes,
    AutoSave,
    ShowFileTree,
    ShowNavigation,
    ShowSearch,
    ShowStatus,
    ShowTerminal,
    ShowReasoningSummaries,
    ShellToolPartsExpanded,
    EditToolPartsExpanded,
    ShowSessionProgressBar,
    ShouldDisplayTabsToast,
}

impl GeneralToggle {
    pub const ALL: [GeneralToggle; 13] = [
        GeneralToggle::ShowCustomAgents,
        GeneralToggle::ReleaseNotes,
        GeneralToggle::AutoSave,
        GeneralToggle::ShowFileTree,
        GeneralToggle::ShowNavigation,
        GeneralToggle::ShowSearch,
        GeneralToggle::ShowStatus,
        GeneralToggle::ShowTerminal,
        GeneralToggle::ShowReasoningSummaries,
        GeneralToggle::ShellToolPartsExpanded,
        GeneralToggle::EditToolPartsExpanded,
        GeneralToggle::ShowSessionProgressBar,
        GeneralToggle::ShouldDisplayTabsToast,
    ];

    const fn key(self) -> &'static str {
        match self {
            Self::AutoSave => "settings/auto-save",
            Self::ReleaseNotes => "settings/release-notes",
            Self::ShowFileTree => "settings/show-file-tree",
            Self::ShowNavigation => "settings/show-navigation",
            Self::ShowSearch => "settings/show-search",
            Self::ShowStatus => "settings/show-status",
            Self::ShowTerminal => "settings/show-terminal",
            Self::ShowReasoningSummaries => "settings/show-reasoning-summaries",
            Self::ShellToolPartsExpanded => "settings/shell-tool-expanded",
            Self::EditToolPartsExpanded => "settings/edit-tool-expanded",
            Self::ShowSessionProgressBar => "settings/show-session-progress",
            Self::ShowCustomAgents => "settings/show-custom-agents",
            Self::ShouldDisplayTabsToast => "settings/tabs-toast",
        }
    }

    /// Command id of the field's switch.
    pub const fn command(self) -> &'static str {
        match self {
            Self::AutoSave => "settings.auto-save",
            Self::ReleaseNotes => "settings.release-notes",
            Self::ShowFileTree => "settings.show-file-tree",
            Self::ShowNavigation => "settings.show-navigation",
            Self::ShowSearch => "settings.show-search",
            Self::ShowStatus => "settings.show-status",
            Self::ShowTerminal => "settings.show-terminal",
            Self::ShowReasoningSummaries => "settings.show-reasoning-summaries",
            Self::ShellToolPartsExpanded => "settings.shell-tool-expanded",
            Self::EditToolPartsExpanded => "settings.edit-tool-expanded",
            Self::ShowSessionProgressBar => "settings.show-session-progress",
            Self::ShowCustomAgents => "settings.show-custom-agents",
            Self::ShouldDisplayTabsToast => "settings.tabs-toast",
        }
    }

    const fn message(self) -> Message {
        match self {
            Self::AutoSave => Message::SettingsAutoSaveLabel,
            Self::ReleaseNotes => Message::SettingsReleaseNotes,
            Self::ShowFileTree => Message::SettingsShowFileTree,
            Self::ShowNavigation => Message::SettingsShowNavigation,
            Self::ShowSearch => Message::SettingsShowSearch,
            Self::ShowStatus => Message::SettingsShowStatus,
            Self::ShowTerminal => Message::SettingsShowTerminal,
            Self::ShowReasoningSummaries => Message::SettingsShowReasoningSummaries,
            Self::ShellToolPartsExpanded => Message::SettingsShellToolExpanded,
            Self::EditToolPartsExpanded => Message::SettingsEditToolExpanded,
            Self::ShowSessionProgressBar => Message::SettingsShowSessionProgress,
            Self::ShowCustomAgents => Message::SettingsShowCustomAgents,
            Self::ShouldDisplayTabsToast => Message::SettingsTabsToast,
        }
    }

    /// The field's committed value.
    pub const fn get(self, general: &GeneralSettings) -> bool {
        match self {
            Self::AutoSave => general.auto_save,
            Self::ReleaseNotes => general.release_notes,
            Self::ShowFileTree => general.show_file_tree,
            Self::ShowNavigation => general.show_navigation,
            Self::ShowSearch => general.show_search,
            Self::ShowStatus => general.show_status,
            Self::ShowTerminal => general.show_terminal,
            Self::ShowReasoningSummaries => general.show_reasoning_summaries,
            Self::ShellToolPartsExpanded => general.shell_tool_parts_expanded,
            Self::EditToolPartsExpanded => general.edit_tool_parts_expanded,
            Self::ShowSessionProgressBar => general.show_session_progress_bar,
            Self::ShowCustomAgents => general.show_custom_agents,
            Self::ShouldDisplayTabsToast => general.should_display_tabs_toast,
        }
    }

    pub(crate) fn slot(self, general: &mut GeneralSettings) -> &mut bool {
        match self {
            Self::AutoSave => &mut general.auto_save,
            Self::ReleaseNotes => &mut general.release_notes,
            Self::ShowFileTree => &mut general.show_file_tree,
            Self::ShowNavigation => &mut general.show_navigation,
            Self::ShowSearch => &mut general.show_search,
            Self::ShowStatus => &mut general.show_status,
            Self::ShowTerminal => &mut general.show_terminal,
            Self::ShowReasoningSummaries => &mut general.show_reasoning_summaries,
            Self::ShellToolPartsExpanded => &mut general.shell_tool_parts_expanded,
            Self::EditToolPartsExpanded => &mut general.edit_tool_parts_expanded,
            Self::ShowSessionProgressBar => &mut general.show_session_progress_bar,
            Self::ShowCustomAgents => &mut general.show_custom_agents,
            Self::ShouldDisplayTabsToast => &mut general.should_display_tabs_toast,
        }
    }
}

pub(super) fn contents() -> Vec<Message> {
    let toggles = GeneralToggle::ALL.into_iter().map(GeneralToggle::message);
    [Message::SettingsFollowupLabel].into_iter().chain(toggles).chain([Message::SettingsOpenFilesWith]).collect()
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    let Some(ui) = &props.settings else { return Vec::new() };
    let general = &ui.general;
    let chosen = FOLLOWUPS.iter().position(|delivery| *delivery == general.followup);
    let label = Message::SettingsFollowupLabel;
    let followup = Segmented::new(FOLLOWUP_KEY, label, FOLLOWUPS.map(Message::followup), chosen);
    let mut behaviour = nodes![SettingRow::new("settings/followup:row", label).control(nodes![followup])];
    behaviour.extend(GeneralToggle::ALL.into_iter().map(|toggle| {
        SettingRow::switch(toggle.key(), toggle.message(), toggle.get(general), toggle.command()).into()
    }));
    let apply = Button::new("settings/open-files-with-apply", Message::SettingsOpenFilesWithApply)
        .sm()
        .press(OPEN_FILES_WITH_APPLY)
        .enabled(!props.pending([SettingsTextField::OpenFilesWith]).is_empty());
    let reset = Button::new("settings/open-files-with-reset", Message::SettingsOpenFilesWithReset)
        .sm()
        .press(OPEN_FILES_WITH_RESET)
        .enabled(!general.open_files_with.is_empty());
    let editor = text_field(
        props,
        SettingsTextField::OpenFilesWith,
        Message::SettingsOpenFilesWith,
        Message::SettingsOpenFilesWithDefault,
    );
    let editor = SettingRow::new("settings/open-files-with:row", Message::SettingsOpenFilesWith)
        .control(nodes![editor, apply, reset]);
    nodes![
        SettingGroup::new("settings/behaviour", Message::SettingsGroupBehaviour).children(behaviour),
        SettingGroup::new("settings/interface", Message::SettingsGroupInterface).children(nodes![editor]),
    ]
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    if id == OPEN_FILES_WITH_APPLY {
        return FeatureAction::applying(props.pending([SettingsTextField::OpenFilesWith]));
    }
    let general = &props.settings.as_ref()?.general;
    if id == OPEN_FILES_WITH_RESET {
        return (!general.open_files_with.is_empty()).then(|| FeatureAction::SetOpenFilesWith(String::new()));
    }
    let toggle = GeneralToggle::ALL.into_iter().find(|toggle| toggle.command() == id)?;
    Some(FeatureAction::SetGeneral(toggle, !toggle.get(general)))
}

pub(super) fn choose(props: &ViewProps, list: &str, index: usize) -> Option<FeatureAction> {
    props.settings.as_ref().filter(|_| list == FOLLOWUP_KEY)?;
    FOLLOWUPS.get(index).copied().map(FeatureAction::SetFollowup)
}
