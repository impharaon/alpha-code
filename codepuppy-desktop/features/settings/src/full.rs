//! The settings page: nine sections behind one tab list, covering every field of the eight
//! preference groups, the manual service endpoints, the memory projection, the capability document
//! and the two clears of stored data. It shows committed values and emits typed field actions;
//! [`FeatureAction::edit_ui`] and [`FeatureAction::edit_endpoints`] build the candidate the settings
//! domain validates and commits, each touching only the field it names.

use codepuppy_contracts::models::SelectedInvalidReason;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::{
    CodePuppySettings, EndpointOverridesV1, GeneralSettings, NotificationSettings, SoundSettings, TitlebarPosition,
};
use std::collections::BTreeMap;

use codepuppy_ui::{
    ActionListButton, Choice, ChoiceLabel, Command, Message, Node, ShortcutReport, ThemeChoice, Tone, UiIntent,
};

use crate::{DocumentHealth, FONT_SIZES, ModelOption};

/// The memory projection's item limit the document accepts; the page offers every value in it.
pub const MEMORY_MAX_ITEMS: std::ops::RangeInclusive<u32> = 1..=40;

/// Names the sections in the intent of their entries ([`SettingsSectionTab::intent`]).
const TABS_KEY: &str = "settings/tabs";
const FOLLOWUP_KEY: &str = "settings/followup";
const TITLEBAR_KEY: &str = "settings/titlebar";
const THEME_KEY: &str = "settings/theme";
const NEW_CHAT_KEY: &str = "settings/new-chat";
const NEW_CHAT_UNAVAILABLE_KEY: &str = "settings/new-chat-unavailable";
const MEMORY_LIMIT_KEY: &str = "settings/memory-max-items";
const KEYBINDS_RESET: &str = "settings.keybinds.reset";
const FONTS_RESET: &str = "settings.fonts.reset";
const OPEN_FILES_WITH_RESET: &str = "settings.open-files-with.reset";
const MEMORY_INJECT_COMMAND: &str = "settings.memory.inject";
const MEMORY_SAVE: &str = "settings.memory.save";
const MEMORY_RELOAD: &str = "settings.memory.reload";
const MEMORY_CANDIDATES_KEY: &str = "settings/memory-candidates";
/// The buttons of every memory candidate, in order: confirm, then dismiss.
const MEMORY_CANDIDATE_BUTTONS: [ActionListButton; 2] = [
    ActionListButton { part: "confirm", message: Message::SettingsMemoryCandidateConfirm.key() },
    ActionListButton { part: "dismiss", message: Message::SettingsMemoryCandidateDismiss.key() },
];
/// What the user allowed for good, each with its button to take it back.
pub const SAVED_RULES: &str = "settings/saved-rules";
const SAVED_RULES_SECTION: &str = "settings/saved-rules-section";
/// Says from when a folder that is taken back is closed: the engine that runs keeps its fence for the turn
/// it works on.
const FOLDER_RULE_HINT: &str = "settings/folder-rule-hint";
/// The action of the rule that opens a folder outside the project.
const FOLDER_RULE: &str = "external_directory";
const REVOKE_BUTTON: ActionListButton = ActionListButton { part: "revoke", message: Message::ModelsCustomRemove.key() };
/// Says that this system has no sandbox, whatever tier a chat is in.
pub const NO_OS_SANDBOX: &str = "settings/no-os-sandbox";
const ENDPOINTS_RESET: &str = "settings.endpoints.reset";
const OPEN_FILES_WITH_APPLY: &str = "settings.open-files-with.apply";
const FONTS_APPLY: &str = "settings.fonts.apply";
const FONT_SIZE_DECREASE: &str = "settings.font-size.decrease";
const FONT_SIZE_INCREASE: &str = "settings.font-size.increase";
/// What the appearance section's apply button applies, in field order.
const FONT_FIELDS: [SettingsTextField; 4] = [
    SettingsTextField::FontSize,
    SettingsTextField::Font(FontSlot::Sans),
    SettingsTextField::Font(FontSlot::Mono),
    SettingsTextField::Font(FontSlot::Terminal),
];
const ENDPOINTS_APPLY: &str = "settings.endpoints.apply";
const CAPABILITY_SAVE: &str = "settings.capability.apply";
const CLEAR_CREDENTIALS: &str = "settings.clear.credentials";
const CLEAR_DATA: &str = "settings.clear.data";
const CLEAR_KEEPS_KEY: &str = "settings/clear-keeps-key";
const FOLLOWUPS: [PromptDelivery; 2] = [PromptDelivery::Queue, PromptDelivery::Steer];
const TITLEBARS: [TitlebarPosition; 2] = [TitlebarPosition::Top, TitlebarPosition::Bottom];

/// One section of the page, in tab order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsSectionTab {
    #[default]
    General,
    Appearance,
    Keybinds,
    Permissions,
    Memory,
    Models,
    Notifications,
    Sounds,
    Endpoints,
}

impl SettingsSectionTab {
    pub const ALL: [SettingsSectionTab; 9] = [
        SettingsSectionTab::General,
        SettingsSectionTab::Appearance,
        SettingsSectionTab::Keybinds,
        SettingsSectionTab::Permissions,
        SettingsSectionTab::Memory,
        SettingsSectionTab::Models,
        SettingsSectionTab::Notifications,
        SettingsSectionTab::Sounds,
        SettingsSectionTab::Endpoints,
    ];

    /// The tab's name.
    pub const fn message(self) -> Message {
        match self {
            Self::General => Message::SettingsTabGeneral,
            Self::Appearance => Message::SettingsTabAppearance,
            Self::Keybinds => Message::SettingsTabKeybinds,
            Self::Permissions => Message::SettingsTabPermissions,
            Self::Memory => Message::SettingsTabMemory,
            Self::Models => Message::SettingsTabModels,
            Self::Notifications => Message::SettingsTabNotifications,
            Self::Sounds => Message::SettingsTabSounds,
            Self::Endpoints => Message::SettingsTabEndpoints,
        }
    }

    /// What can be set in it, for a search to find it by.
    pub fn contents(self) -> Vec<Message> {
        match self {
            Self::General => {
                let toggles = GeneralToggle::ALL.into_iter().map(GeneralToggle::message);
                [Message::SettingsFollowupLabel]
                    .into_iter()
                    .chain(toggles)
                    .chain([Message::SettingsOpenFilesWith])
                    .collect()
            }
            Self::Appearance => {
                let fonts = FontSlot::ALL.into_iter().map(FontSlot::message);
                [Message::SettingsThemeLabel, Message::SettingsFontSizeLabel].into_iter().chain(fonts).collect()
            }
            Self::Keybinds => vec![Message::SettingsKeybindsLabel],
            Self::Permissions => vec![Message::ApprovalAllowAlways, Message::SettingsCapabilityLabel],
            Self::Memory => {
                vec![Message::SettingsMemoryInject, Message::SettingsMemoryMaxItems, Message::SettingsMemoryText]
            }
            Self::Models => vec![Message::SettingsNewChatModelLabel],
            Self::Notifications => {
                vec![Message::SettingsNotifyAgent, Message::SettingsNotifyPermissions, Message::SettingsNotifyErrors]
            }
            Self::Sounds => {
                vec![Message::SettingsSoundAgent, Message::SettingsSoundPermissions, Message::SettingsSoundErrors]
            }
            Self::Endpoints => EndpointKind::ALL.into_iter().map(EndpointKind::message).collect(),
        }
    }

    /// What a press on the entry of this section asks for. The sidebar of the window has the entries.
    pub fn intent(self) -> UiIntent {
        let index = Self::ALL.iter().position(|section| *section == self).unwrap_or_default();
        UiIntent::Choose { listbox: TABS_KEY, index }
    }

    /// Key of the entry of this section.
    pub const fn tab_key(self) -> &'static str {
        match self {
            Self::General => "settings/tab-general",
            Self::Appearance => "settings/tab-appearance",
            Self::Keybinds => "settings/tab-keybinds",
            Self::Permissions => "settings/tab-permissions",
            Self::Memory => "settings/tab-memory",
            Self::Models => "settings/tab-models",
            Self::Notifications => "settings/tab-notifications",
            Self::Sounds => "settings/tab-sounds",
            Self::Endpoints => "settings/tab-endpoints",
        }
    }

    /// Key of the section's content.
    pub const fn section_key(self) -> &'static str {
        match self {
            Self::General => "settings/section-general",
            Self::Appearance => "settings/section-appearance",
            Self::Keybinds => "settings/section-keybinds",
            Self::Permissions => "settings/section-permissions",
            Self::Memory => "settings/section-memory",
            Self::Models => "settings/section-models",
            Self::Notifications => "settings/section-notifications",
            Self::Sounds => "settings/section-sounds",
            Self::Endpoints => "settings/section-endpoints",
        }
    }
}

/// An on/off field of the general group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GeneralToggle {
    AutoSave,
    ReleaseNotes,
    ShowFileTree,
    ShowNavigation,
    ShowSearch,
    ShowStatus,
    ShowTerminal,
    ShowReasoningSummaries,
    ShellToolPartsExpanded,
    EditToolPartsExpanded,
    ShowSessionProgressBar,
    ShowCustomAgents,
    ShouldDisplayTabsToast,
}

impl GeneralToggle {
    pub const ALL: [GeneralToggle; 13] = [
        GeneralToggle::AutoSave,
        GeneralToggle::ReleaseNotes,
        GeneralToggle::ShowFileTree,
        GeneralToggle::ShowNavigation,
        GeneralToggle::ShowSearch,
        GeneralToggle::ShowStatus,
        GeneralToggle::ShowTerminal,
        GeneralToggle::ShowReasoningSummaries,
        GeneralToggle::ShellToolPartsExpanded,
        GeneralToggle::EditToolPartsExpanded,
        GeneralToggle::ShowSessionProgressBar,
        GeneralToggle::ShowCustomAgents,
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
            Self::AutoSave => crate::AUTO_SAVE_COMMAND,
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

    fn slot(self, general: &mut GeneralSettings) -> &mut bool {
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

/// A font family field of the appearance group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FontSlot {
    Sans,
    Mono,
    Terminal,
}

impl FontSlot {
    pub const ALL: [FontSlot; 3] = [FontSlot::Sans, FontSlot::Mono, FontSlot::Terminal];

    const fn key(self) -> &'static str {
        match self {
            Self::Sans => "settings/font-sans",
            Self::Mono => "settings/font-mono",
            Self::Terminal => "settings/font-terminal",
        }
    }

    const fn message(self) -> Message {
        match self {
            Self::Sans => Message::SettingsFontSans,
            Self::Mono => Message::SettingsFontMono,
            Self::Terminal => Message::SettingsFontTerminal,
        }
    }

    fn slot(self, ui: &mut CodePuppySettings) -> &mut String {
        match self {
            Self::Sans => &mut ui.appearance.sans,
            Self::Mono => &mut ui.appearance.mono,
            Self::Terminal => &mut ui.appearance.terminal,
        }
    }

    fn value(self, ui: &CodePuppySettings) -> &str {
        match self {
            Self::Sans => &ui.appearance.sans,
            Self::Mono => &ui.appearance.mono,
            Self::Terminal => &ui.appearance.terminal,
        }
    }
}

/// An event the user can be told about, by notification and by sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlertKind {
    /// An answer finished.
    Agent,
    /// A tool request needs approval.
    Permissions,
    Errors,
}

impl AlertKind {
    pub const ALL: [AlertKind; 3] = [AlertKind::Agent, AlertKind::Permissions, AlertKind::Errors];

    const fn notify_key(self) -> &'static str {
        match self {
            Self::Agent => "settings/notify-agent",
            Self::Permissions => "settings/notify-permissions",
            Self::Errors => "settings/notify-errors",
        }
    }

    /// Command id of the notification switch.
    pub const fn notify_command(self) -> &'static str {
        match self {
            Self::Agent => "settings.notify.agent",
            Self::Permissions => "settings.notify.permissions",
            Self::Errors => "settings.notify.errors",
        }
    }

    const fn notify_message(self) -> Message {
        match self {
            Self::Agent => Message::SettingsNotifyAgent,
            Self::Permissions => Message::SettingsNotifyPermissions,
            Self::Errors => Message::SettingsNotifyErrors,
        }
    }

    const fn sound_switch_key(self) -> &'static str {
        match self {
            Self::Agent => "settings/sound-agent-enabled",
            Self::Permissions => "settings/sound-permissions-enabled",
            Self::Errors => "settings/sound-errors-enabled",
        }
    }

    /// Command id of the sound switch.
    pub const fn sound_command(self) -> &'static str {
        match self {
            Self::Agent => "settings.sound.agent-enabled",
            Self::Permissions => "settings.sound.permissions-enabled",
            Self::Errors => "settings.sound.errors-enabled",
        }
    }

    const fn sound_switch_message(self) -> Message {
        match self {
            Self::Agent => Message::SettingsSoundAgentEnabled,
            Self::Permissions => Message::SettingsSoundPermissionsEnabled,
            Self::Errors => Message::SettingsSoundErrorsEnabled,
        }
    }

    const fn sound_list_key(self) -> &'static str {
        match self {
            Self::Agent => "settings/sound-agent",
            Self::Permissions => "settings/sound-permissions",
            Self::Errors => "settings/sound-errors",
        }
    }

    /// Key of each choice in the sound list; one per list, so the same sound in two lists is
    /// two distinct controls.
    const fn sound_option_key(self) -> &'static str {
        match self {
            Self::Agent => "settings/sound-agent-option",
            Self::Permissions => "settings/sound-permissions-option",
            Self::Errors => "settings/sound-errors-option",
        }
    }

    const fn sound_list_message(self) -> Message {
        match self {
            Self::Agent => Message::SettingsSoundAgent,
            Self::Permissions => Message::SettingsSoundPermissions,
            Self::Errors => Message::SettingsSoundErrors,
        }
    }

    const fn notified(self, notifications: &NotificationSettings) -> bool {
        match self {
            Self::Agent => notifications.agent,
            Self::Permissions => notifications.permissions,
            Self::Errors => notifications.errors,
        }
    }

    const fn sound_enabled(self, sounds: &SoundSettings) -> bool {
        match self {
            Self::Agent => sounds.agent_enabled,
            Self::Permissions => sounds.permissions_enabled,
            Self::Errors => sounds.errors_enabled,
        }
    }

    fn sound(self, sounds: &SoundSettings) -> &str {
        match self {
            Self::Agent => &sounds.agent,
            Self::Permissions => &sounds.permissions,
            Self::Errors => &sounds.errors,
        }
    }
}

/// A manually overridable service endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EndpointKind {
    Web,
    Platform,
    Account,
    Cloud,
    Mcp,
}

impl EndpointKind {
    pub const ALL: [EndpointKind; 5] =
        [EndpointKind::Web, EndpointKind::Platform, EndpointKind::Account, EndpointKind::Cloud, EndpointKind::Mcp];

    const fn key(self) -> &'static str {
        match self {
            Self::Web => "settings/endpoint-web",
            Self::Platform => "settings/endpoint-platform",
            Self::Account => "settings/endpoint-account",
            Self::Cloud => "settings/endpoint-cloud",
            Self::Mcp => "settings/endpoint-mcp",
        }
    }

    const fn message(self) -> Message {
        match self {
            Self::Web => Message::SettingsEndpointWeb,
            Self::Platform => Message::SettingsEndpointPlatform,
            Self::Account => Message::SettingsEndpointAccount,
            Self::Cloud => Message::SettingsEndpointCloud,
            Self::Mcp => Message::SettingsEndpointMcp,
        }
    }

    /// The override in effect for this endpoint, if any.
    pub const fn get(self, endpoints: &EndpointOverridesV1) -> Option<&String> {
        match self {
            Self::Web => endpoints.web.as_ref(),
            Self::Platform => endpoints.platform.as_ref(),
            Self::Account => endpoints.account.as_ref(),
            Self::Cloud => endpoints.cloud.as_ref(),
            Self::Mcp => endpoints.mcp.as_ref(),
        }
    }

    fn slot(self, endpoints: &mut EndpointOverridesV1) -> &mut Option<String> {
        match self {
            Self::Web => &mut endpoints.web,
            Self::Platform => &mut endpoints.platform,
            Self::Account => &mut endpoints.account,
            Self::Cloud => &mut endpoints.cloud,
            Self::Mcp => &mut endpoints.mcp,
        }
    }
}

/// A field of the page the user types into. Keystrokes and input method events reach the field
/// that has focus; what is typed stays the window's own draft until it is applied (single-line
/// fields: Return or the section's apply button) or saved (the memory text).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SettingsTextField {
    OpenFilesWith,
    /// The font size as typed; a size outside [`FONT_SIZES`] is not applied.
    FontSize,
    Font(FontSlot),
    Endpoint(EndpointKind),
    /// The memory projection; its draft belongs to the memory editor, not to this page.
    Memory,
    /// The user capability document (`config.jsonc`), edited as the text it is.
    Capability,
}

impl SettingsTextField {
    pub const ALL: [SettingsTextField; 12] = [
        SettingsTextField::OpenFilesWith,
        SettingsTextField::FontSize,
        SettingsTextField::Font(FontSlot::Sans),
        SettingsTextField::Font(FontSlot::Mono),
        SettingsTextField::Font(FontSlot::Terminal),
        SettingsTextField::Endpoint(EndpointKind::Web),
        SettingsTextField::Endpoint(EndpointKind::Platform),
        SettingsTextField::Endpoint(EndpointKind::Account),
        SettingsTextField::Endpoint(EndpointKind::Cloud),
        SettingsTextField::Endpoint(EndpointKind::Mcp),
        SettingsTextField::Memory,
        SettingsTextField::Capability,
    ];

    /// Key of the field's text box.
    pub const fn key(self) -> &'static str {
        match self {
            Self::OpenFilesWith => "settings/open-files-with",
            Self::FontSize => "settings/font-size",
            Self::Font(slot) => slot.key(),
            Self::Endpoint(kind) => kind.key(),
            Self::Memory => "settings/memory-text",
            Self::Capability => "settings/capability-text",
        }
    }

    /// The field whose text box is keyed `key`.
    pub fn from_key(key: &str) -> Option<SettingsTextField> {
        Self::ALL.into_iter().find(|field| field.key() == key)
    }

    /// Return starts a new line instead of applying the field.
    pub const fn multiline(self) -> bool {
        matches!(self, Self::Memory | Self::Capability)
    }

    /// The value committed for this field, as the field shows it; `None` while it cannot be read.
    pub fn committed(self, ui: Option<&CodePuppySettings>, endpoints: Option<&EndpointOverridesV1>) -> Option<String> {
        match self {
            Self::OpenFilesWith => ui.map(|ui| ui.general.open_files_with.clone()),
            Self::FontSize => ui.map(|ui| ui.appearance.font_size.to_string()),
            Self::Font(slot) => ui.map(|ui| slot.value(ui).to_owned()),
            Self::Endpoint(kind) => endpoints.map(|endpoints| kind.get(endpoints).cloned().unwrap_or_default()),
            Self::Memory | Self::Capability => None,
        }
    }

    /// Whether a draft of `text` would commit exactly `committed`, so nothing is left to apply.
    pub fn settled(self, text: &str, committed: &str) -> bool {
        match self {
            Self::Endpoint(_) => text.trim() == committed,
            Self::FontSize => typed_font_size(text).is_some_and(|size| size.to_string() == committed),
            _ => text == committed,
        }
    }

    /// The action applying `text` to this single-line field; `None` for a multiline text.
    pub fn apply(self, text: String) -> Option<FeatureAction> {
        (!self.multiline()).then(|| FeatureAction::ApplyText(vec![(self, text)]))
    }
}

/// The font size `text` names, when it is one the desktop takes.
fn typed_font_size(text: &str) -> Option<u32> {
    text.trim().parse().ok().filter(|size| FONT_SIZES.contains(size))
}

/// Whether the memory projection shown matches what conversations receive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MemoryProjectionStatus {
    Synced,
    /// An edit is being written.
    Pending,
    /// The memory changed elsewhere since it was shown; saving would overwrite that change.
    Conflict,
    /// The last edit was not written, for this reason. The text is still the window's.
    NotSaved(Message),
    /// It cannot be read, for this reason.
    Unavailable(Message),
}

/// An agent-proposed memory waiting for the user (never part of the editable text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryCandidateView {
    /// The entry's identity in the memory file.
    pub id: String,
    pub text: String,
}

/// The memory projection as the memory domain publishes it, with the window's draft of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryProjectionView {
    pub status: MemoryProjectionStatus,
    /// The text shown and edited (the window's draft once the user types).
    pub text: String,
    /// Candidates the user may confirm or dismiss, in stored order.
    pub candidates: Vec<MemoryCandidateView>,
}

impl MemoryProjectionView {
    const fn message(&self) -> Message {
        match self.status {
            MemoryProjectionStatus::Synced => Message::SettingsMemorySynced,
            MemoryProjectionStatus::Pending => Message::SettingsMemoryPending,
            MemoryProjectionStatus::Conflict => Message::SettingsMemoryConflict,
            MemoryProjectionStatus::NotSaved(reason) | MemoryProjectionStatus::Unavailable(reason) => reason,
        }
    }

    const fn can_save(&self) -> bool {
        matches!(self.status, MemoryProjectionStatus::Synced | MemoryProjectionStatus::NotSaved(_))
    }
}

/// How the capability document stands between the disk and this window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CapabilityDocumentStatus {
    /// The window shows what is stored.
    Stored,
    /// The window's text differs from what is stored.
    Edited,
    /// The window's text is being written.
    Saving,
    /// The document cannot be read as text.
    Unavailable,
}

/// The user capability document with the window's edit of it.
#[derive(Clone, PartialEq, Eq)]
pub struct CapabilityDocumentView {
    pub status: CapabilityDocumentStatus,
    /// The text shown and edited (the window's own once the user types).
    pub text: String,
    /// Why what is stored has no effect or cannot be shown.
    pub problem: Option<CapabilityProblemView>,
}

/// What is wrong with the stored capability document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityProblemView {
    pub reason: Message,
    /// The file it is in, to be opened wherever the user mends it.
    pub file: String,
}

impl std::fmt::Debug for CapabilityDocumentView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A server entry may hold a credential the user typed: only the size is shown.
        f.debug_struct("CapabilityDocumentView")
            .field("status", &self.status)
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// One call the user allowed for good: an engine permission action and what it is allowed for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SavedRuleView {
    pub action: String,
    pub resource: String,
}

impl SavedRuleView {
    /// The rule in the user's words where it has some: a folder or a command as it is, anything else with
    /// the action it allows (`capabilityContent` of `settings-tools.tsx`).
    fn label(&self) -> String {
        let resource = self.resource.as_str();
        match self.action.as_str() {
            FOLDER_RULE => resource.strip_suffix("/*").or_else(|| resource.strip_suffix("\\*")),
            "shell" | "bash" => resource.strip_suffix(" *"),
            action if resource == "*" => Some(action),
            action => return format!("{action} · {resource}"),
        }
        .unwrap_or(resource)
        .to_owned()
    }
}

/// Everything the full page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub section: SettingsSectionTab,
    pub health: DocumentHealth,
    /// The committed preferences; `None` while no valid UI authority is readable.
    pub settings: Option<CodePuppySettings>,
    /// The manual endpoints; `None` while the document cannot be read.
    pub endpoints: Option<EndpointOverridesV1>,
    pub memory: MemoryProjectionView,
    /// The capability document; `None` until it was read, or where no editor of it is connected.
    pub capability: Option<CapabilityDocumentView>,
    /// What the user allowed for good where the window works, for the account that is signed in.
    pub saved_rules: Vec<SavedRuleView>,
    /// Whether this system confines what the assistant runs.
    pub os_sandbox: bool,
    /// Whether what opens the stored credentials is in the keychain of the system, where a clear leaves it.
    pub keychain: bool,
    /// A clear of stored data runs; no other can start.
    pub clearing: bool,
    /// The model this window would send on waits for a membership or wallet balance.
    pub needs_credit: bool,
    pub revision: Option<String>,
    pub last_error: Option<Message>,
    /// The scheme picked in this window while the document could not be read. It holds here only.
    pub unsaved_scheme: Option<ThemeChoice>,
    pub new_chat_options: Vec<ModelOption>,
    /// Sound ids the page offers; a committed sound outside the list is shown too.
    pub sound_options: Vec<String>,
    /// The shortcut list of the platform the window runs on, built from `settings.keybinds`.
    pub shortcuts: ShortcutReport,
    /// What the window typed into single-line fields and has not applied yet.
    pub text_drafts: BTreeMap<SettingsTextField, String>,
    /// The input method's open composition and the field it is in; shown after the field's
    /// text and not part of it.
    pub composing: Option<(SettingsTextField, String)>,
}

impl ViewProps {
    /// The text a single-line field shows: the window's draft, else the committed value.
    pub fn field_text(&self, field: SettingsTextField) -> Option<String> {
        match field {
            SettingsTextField::Memory => return Some(self.memory.text.clone()),
            SettingsTextField::Capability => return self.capability.as_ref().map(|document| document.text.clone()),
            _ => {}
        }
        self.text_drafts
            .get(&field)
            .cloned()
            .or_else(|| field.committed(self.settings.as_ref(), self.endpoints.as_ref()))
    }

    /// Drafts of `fields` that differ from what is committed, in field order.
    fn pending(&self, fields: impl IntoIterator<Item = SettingsTextField>) -> Vec<(SettingsTextField, String)> {
        fields
            .into_iter()
            .filter_map(|field| {
                let draft = self.text_drafts.get(&field)?;
                let committed = field.committed(self.settings.as_ref(), self.endpoints.as_ref())?;
                (!field.settled(draft, &committed)).then(|| (field, draft.clone()))
            })
            .collect()
    }

    /// Whether `field` takes typing now.
    pub fn editable(&self, field: SettingsTextField) -> bool {
        match field {
            SettingsTextField::Memory => !matches!(self.memory.status, MemoryProjectionStatus::Unavailable(_)),
            // What is being written is what the window shows until the write lands.
            SettingsTextField::Capability => self.capability.as_ref().is_some_and(|document| {
                matches!(document.status, CapabilityDocumentStatus::Stored | CapabilityDocumentStatus::Edited)
            }),
            SettingsTextField::Endpoint(_) => self.endpoints.is_some(),
            SettingsTextField::OpenFilesWith | SettingsTextField::FontSize | SettingsTextField::Font(_) => {
                self.settings.is_some()
            }
        }
    }

    /// The font size `by` away from the one shown; `None` past either end of the range. A typed
    /// text that names no size is stepped over from the committed one.
    fn stepped_font_size(&self, by: i32) -> Option<u32> {
        let committed = self.settings.as_ref()?.appearance.font_size;
        let typed = self.text_drafts.get(&SettingsTextField::FontSize).and_then(|text| typed_font_size(text));
        typed.unwrap_or(committed).checked_add_signed(by).filter(|size| FONT_SIZES.contains(size))
    }
}

/// What a press on the full page asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    SelectSection(SettingsSectionTab),
    SetGeneral(GeneralToggle, bool),
    SetFollowup(PromptDelivery),
    SetTitlebar(TitlebarPosition),
    /// Editor bundle id; empty means the system default.
    SetOpenFilesWith(String),
    SetFontSize(u32),
    /// Font family; empty means the default.
    SetFont(FontSlot, String),
    /// Every font family back to the default.
    ResetFonts,
    /// Light or dark for every window that is not switched for now.
    SetTheme(ThemeChoice),
    /// Drops the overrides of every listed command; overrides of other surfaces are kept.
    ResetKeybinds,
    SetMemoryInject(bool),
    SetMemoryMaxItems(u32),
    /// Write the shown memory text.
    SaveMemory(String),
    /// Throw away the draft and show the memory as it is now.
    ReloadMemory,
    /// The user confirms the candidate with this identity: it enters conversations from now on.
    ConfirmMemoryCandidate(String),
    /// The user dismisses the candidate with this identity: it is deleted (ADR-025#workspace).
    DismissMemoryCandidate(String),
    /// The window's typed text of these single-line fields, applied together.
    ApplyText(Vec<(SettingsTextField, String)>),
    /// `provider/model`, or empty for automatic.
    SetNewChatModel(String),
    SetNotification(AlertKind, bool),
    SetSoundEnabled(AlertKind, bool),
    SetSound(AlertKind, String),
    /// `None` returns the endpoint to its default.
    SetEndpoint(EndpointKind, Option<String>),
    ResetEndpoints,
    /// Store this text as the capability document.
    SaveCapability(String),
    /// Take back a call the user allowed for good: it is asked about again from now on.
    RevokeRule(SavedRuleView),
    /// Open the Code Puppy account page, where a membership or balance is topped up.
    OpenAccount,
    /// Sign out and forget every stored credential.
    ClearCredentials,
    /// Remove everything the desktop stored on this computer.
    ClearData,
    /// Explicit repair: back up the unusable document, then rebuild it.
    Repair,
}

impl FeatureAction {
    /// Applies this action to the `ui` candidate, touching only the field it names. Returns false
    /// (and leaves `ui` untouched) when the action does not edit the `ui` section or its value is
    /// out of range.
    pub fn edit_ui(&self, ui: &mut CodePuppySettings) -> bool {
        match self {
            Self::SetGeneral(toggle, on) => *toggle.slot(&mut ui.general) = *on,
            Self::SetFollowup(delivery) => ui.general.followup = *delivery,
            Self::SetTitlebar(position) => ui.general.mobile_titlebar_position = *position,
            Self::SetOpenFilesWith(bundle) => ui.general.open_files_with.clone_from(bundle),
            Self::SetTheme(scheme) => ui.appearance.color_scheme = *scheme,
            Self::SetFontSize(size) => ui.appearance.font_size = *size,
            Self::SetFont(slot, family) => slot.slot(ui).clone_from(family),
            Self::ResetFonts => FontSlot::ALL.into_iter().for_each(|slot| slot.slot(ui).clear()),
            Self::ResetKeybinds => ui.keybinds.retain(|id, _| Command::from_id_str(id).is_none()),
            Self::SetMemoryInject(on) => ui.memory.inject = *on,
            Self::SetMemoryMaxItems(limit) if MEMORY_MAX_ITEMS.contains(limit) => ui.memory.max_items = *limit,
            Self::ApplyText(fields) => {
                let mut next = ui.clone();
                for (field, text) in fields {
                    match field {
                        SettingsTextField::OpenFilesWith => next.general.open_files_with.clone_from(text),
                        SettingsTextField::FontSize => match typed_font_size(text) {
                            Some(size) => next.appearance.font_size = size,
                            None => return false,
                        },
                        SettingsTextField::Font(slot) => slot.slot(&mut next).clone_from(text),
                        SettingsTextField::Endpoint(_) | SettingsTextField::Memory | SettingsTextField::Capability => {
                            return false;
                        }
                    }
                }
                if fields.is_empty() {
                    return false;
                }
                *ui = next;
            }
            Self::SetNewChatModel(reference) => ui.models.new_chat.clone_from(reference),
            Self::SetNotification(kind, on) => match kind {
                AlertKind::Agent => ui.notifications.agent = *on,
                AlertKind::Permissions => ui.notifications.permissions = *on,
                AlertKind::Errors => ui.notifications.errors = *on,
            },
            Self::SetSoundEnabled(kind, on) => match kind {
                AlertKind::Agent => ui.sounds.agent_enabled = *on,
                AlertKind::Permissions => ui.sounds.permissions_enabled = *on,
                AlertKind::Errors => ui.sounds.errors_enabled = *on,
            },
            Self::SetSound(kind, sound) => match kind {
                AlertKind::Agent => ui.sounds.agent.clone_from(sound),
                AlertKind::Permissions => ui.sounds.permissions.clone_from(sound),
                AlertKind::Errors => ui.sounds.errors.clone_from(sound),
            },
            Self::SelectSection(_)
            | Self::SetMemoryMaxItems(_)
            | Self::SaveMemory(_)
            | Self::ReloadMemory
            | Self::ConfirmMemoryCandidate(_)
            | Self::DismissMemoryCandidate(_)
            | Self::SetEndpoint(..)
            | Self::ResetEndpoints
            | Self::SaveCapability(_)
            | Self::RevokeRule(_)
            | Self::OpenAccount
            | Self::ClearCredentials
            | Self::ClearData
            | Self::Repair => return false,
        }
        true
    }

    /// Applies this action to the manual endpoints, touching only the endpoint it names. Returns
    /// false when the action does not edit endpoints. A blank override means the default.
    pub fn edit_endpoints(&self, endpoints: &mut EndpointOverridesV1) -> bool {
        match self {
            Self::SetEndpoint(kind, url) => {
                *kind.slot(endpoints) = url.as_deref().map(str::trim).filter(|url| !url.is_empty()).map(str::to_owned);
            }
            Self::ResetEndpoints => EndpointKind::ALL.into_iter().for_each(|kind| *kind.slot(endpoints) = None),
            Self::ApplyText(fields) => {
                let kinds: Option<Vec<(EndpointKind, &String)>> = fields
                    .iter()
                    .map(|(field, text)| match field {
                        SettingsTextField::Endpoint(kind) => Some((*kind, text)),
                        _ => None,
                    })
                    .collect();
                let Some(kinds) = kinds.filter(|kinds| !kinds.is_empty()) else { return false };
                for (kind, url) in kinds {
                    *kind.slot(endpoints) = Some(url.trim()).filter(|url| !url.is_empty()).map(str::to_owned);
                }
            }
            _ => return false,
        }
        true
    }
}

fn listbox(key: &'static str, message: Message, choices: Vec<Choice>) -> Node {
    Node::Listbox { key, message: message.key(), choices }
}

/// `options` followed by `committed` when it is not among them, both as is.
fn with_committed(options: &[String], committed: &str) -> Vec<String> {
    let mut values = options.to_vec();
    if !committed.is_empty() && !values.iter().any(|value| value == committed) {
        values.push(committed.to_owned());
    }
    values
}

fn numbers_with(offered: &[u32], committed: Option<u32>) -> Vec<u32> {
    let mut numbers = offered.to_vec();
    if let Some(value) = committed.filter(|value| !numbers.contains(value)) {
        numbers.push(value);
        numbers.sort_unstable();
    }
    numbers
}

/// Every limit the document accepts, and a committed limit outside them.
fn memory_limits(committed: Option<u32>) -> Vec<u32> {
    let offered: Vec<u32> = MEMORY_MAX_ITEMS.collect();
    numbers_with(&offered, committed)
}

/// The field's text box: a text input showing the window's draft (or the committed value), or,
/// while the input method composes in it, a text box showing the composition after the text.
fn text_field(props: &ViewProps, field: SettingsTextField, label: Message, placeholder: Message) -> Node {
    let value = props.field_text(field).unwrap_or_default();
    match &props.composing {
        Some((composing, preedit)) if *composing == field => {
            Node::Textbox { key: field.key(), message: label.key(), value, preedit: Some(preedit.clone()) }
        }
        _ => Node::TextInput {
            key: field.key(),
            label_message: label.key(),
            value,
            placeholder_message: placeholder.key(),
            editable: props.editable(field),
        },
    }
}

fn apply_button(key: &'static str, message: Message, command: &'static str, enabled: bool) -> Node {
    Node::Button { key, message: message.key(), command, enabled }
}

fn general(props: &ViewProps, ui: &CodePuppySettings) -> Vec<Node> {
    let mut nodes: Vec<Node> = GeneralToggle::ALL
        .into_iter()
        .map(|toggle| Node::Switch {
            key: toggle.key(),
            message: toggle.message().key(),
            on: toggle.get(&ui.general),
            command: toggle.command(),
        })
        .collect();
    nodes.push(listbox(
        FOLLOWUP_KEY,
        Message::SettingsFollowupLabel,
        FOLLOWUPS
            .into_iter()
            .map(|delivery| {
                let key = if delivery == PromptDelivery::Queue {
                    "settings/followup-queue"
                } else {
                    "settings/followup-steer"
                };
                Choice::message(key, Message::followup(delivery).key(), ui.general.followup == delivery, true)
            })
            .collect(),
    ));
    nodes.push(listbox(
        TITLEBAR_KEY,
        Message::SettingsTitlebarLabel,
        TITLEBARS
            .into_iter()
            .map(|position| {
                let (key, message) = match position {
                    TitlebarPosition::Top => ("settings/titlebar-top", Message::SettingsTitlebarTop),
                    TitlebarPosition::Bottom => ("settings/titlebar-bottom", Message::SettingsTitlebarBottom),
                };
                Choice::message(key, message.key(), ui.general.mobile_titlebar_position == position, true)
            })
            .collect(),
    ));
    nodes.push(text_field(
        props,
        SettingsTextField::OpenFilesWith,
        Message::SettingsOpenFilesWith,
        Message::SettingsOpenFilesWithDefault,
    ));
    nodes.push(apply_button(
        "settings/open-files-with-apply",
        Message::SettingsOpenFilesWithApply,
        OPEN_FILES_WITH_APPLY,
        !props.pending([SettingsTextField::OpenFilesWith]).is_empty(),
    ));
    nodes.push(Node::Button {
        key: "settings/open-files-with-reset",
        message: Message::SettingsOpenFilesWithReset.key(),
        command: OPEN_FILES_WITH_RESET,
        enabled: !ui.general.open_files_with.is_empty(),
    });
    nodes
}

/// The two clears of what the desktop stored. They work whatever the settings document holds, so
/// they stay when it cannot be read.
fn clear_controls(props: &ViewProps) -> Node {
    let button = |key, message: Message, command| Node::Button {
        key,
        message: message.key(),
        command,
        enabled: !props.clearing,
    };
    Node::Row {
        key: "settings/clear-actions",
        children: vec![
            button("settings/clear-credentials", Message::SettingsClearCredentials, CLEAR_CREDENTIALS),
            button("settings/clear-data", Message::SettingsClearData, CLEAR_DATA),
        ],
    }
}

fn theme_control(theme: ThemeChoice) -> Node {
    listbox(
        THEME_KEY,
        Message::SettingsThemeLabel,
        ThemeChoice::ALL
            .into_iter()
            .map(|choice| {
                Choice::message("settings/theme-option", Message::theme_choice(choice).key(), choice == theme, true)
            })
            .collect(),
    )
}

/// The font size as a number to type over, between a step down and a step up: every size of the
/// range within one line, whatever the window's height.
fn font_size_control(props: &ViewProps) -> Node {
    Node::Row {
        key: "settings/font-size-row",
        children: vec![
            Node::Button {
                key: "settings/font-size-decrease",
                message: Message::SettingsFontSizeDecrease.key(),
                command: FONT_SIZE_DECREASE,
                enabled: props.stepped_font_size(-1).is_some(),
            },
            text_field(
                props,
                SettingsTextField::FontSize,
                Message::SettingsFontSizeLabel,
                Message::SettingsFontSizeRange,
            ),
            Node::Button {
                key: "settings/font-size-increase",
                message: Message::SettingsFontSizeIncrease.key(),
                command: FONT_SIZE_INCREASE,
                enabled: props.stepped_font_size(1).is_some(),
            },
        ],
    }
}

fn appearance(props: &ViewProps, ui: Option<&CodePuppySettings>) -> Vec<Node> {
    let mut nodes = Vec::new();
    if let Some(ui) = ui {
        nodes.push(font_size_control(props));
        for slot in FontSlot::ALL {
            nodes.push(text_field(props, SettingsTextField::Font(slot), slot.message(), Message::SettingsFontDefault));
        }
        nodes.push(Node::Row {
            key: "settings/fonts-actions",
            children: vec![
                apply_button(
                    "settings/fonts-apply",
                    Message::SettingsFontsApply,
                    FONTS_APPLY,
                    !props.pending(FONT_FIELDS).is_empty(),
                ),
                Node::Button {
                    key: "settings/fonts-reset",
                    message: Message::SettingsFontReset.key(),
                    command: FONTS_RESET,
                    enabled: FontSlot::ALL.into_iter().any(|slot| !slot.value(ui).is_empty()),
                },
            ],
        });
    }
    let unsaved = props.unsaved_scheme.filter(|_| ui.is_none());
    let saved = ui.map(|ui| ui.appearance.color_scheme);
    nodes.push(theme_control(saved.or(unsaved).unwrap_or_default()));
    if unsaved.is_some() {
        nodes.push(Node::Row {
            key: "settings/theme-unsaved-row",
            children: vec![
                Node::Badge {
                    key: "settings/theme-unsaved",
                    tone: Tone::Warning,
                    label: ChoiceLabel::Message(Message::SettingsThemeUnsaved.key()),
                },
                Node::Button {
                    key: "settings/theme-repair",
                    message: Message::SettingsRepair.key(),
                    command: Command::SettingsRepair.id_str(),
                    enabled: repairable(props.health),
                },
            ],
        });
    }
    nodes
}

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
        Command::CheckForUpdates => "settings/keybind-check-for-updates",
        Command::ExportLogs => "settings/keybind-logs-export",
        Command::Relaunch => "settings/keybind-relaunch",
        Command::BackUpChats => "settings/keybind-chats-backup",
        Command::ExportChats => "settings/keybind-chats-export",
        Command::OpenBackups => "settings/keybind-chats-backups",
        Command::ClearData => "settings/keybind-data-clear",
        Command::UninstallHelp => "settings/keybind-help-uninstall",
        Command::Licences => "settings/keybind-help-licences",
        Command::About => "settings/keybind-about",
    }
}

fn keybinds(shortcuts: &ShortcutReport) -> Vec<Node> {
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
    nodes.push(Node::Button {
        key: "settings/keybinds-reset",
        message: Message::SettingsKeybindsReset.key(),
        command: KEYBINDS_RESET,
        enabled: shortcuts.has_overrides(),
    });
    nodes
}

/// What holds for every chat. What one may do without asking is its own tier, chosen in the chat (U-27).
fn permissions(props: &ViewProps) -> Vec<Node> {
    let mut nodes = Vec::new();
    if !props.os_sandbox {
        nodes.push(Node::Notice { key: NO_OS_SANDBOX, message: Message::PermissionNoOsSandbox.key() });
    }
    if !props.saved_rules.is_empty() {
        let mut children = Vec::new();
        if props.saved_rules.iter().any(|rule| rule.action == FOLDER_RULE) {
            children.push(Node::Notice { key: FOLDER_RULE_HINT, message: Message::SettingsFolderRuleHint.key() });
        }
        children.push(Node::ActionList {
            key: SAVED_RULES,
            label_message: Message::ApprovalAllowAlways.key(),
            buttons: vec![REVOKE_BUTTON],
            entries: props.saved_rules.iter().map(SavedRuleView::label).collect(),
            enabled: true,
        });
        nodes.push(Node::Section {
            key: SAVED_RULES_SECTION,
            title_message: Message::ApprovalAllowAlways.key(),
            children,
        });
    }
    nodes
}

/// The capability document as text and its save button. A refused save shows where every refused edit
/// of the page does.
fn capability(props: &ViewProps, document: &CapabilityDocumentView) -> Vec<Node> {
    let mut nodes = Vec::new();
    if let Some(CapabilityProblemView { reason, file }) = &document.problem {
        nodes.push(Node::Alert { key: "settings/capability-problem", message: reason.key() });
        nodes.push(Node::Text { key: "settings/capability-file", text: file.clone() });
    }
    nodes.push(text_field(
        props,
        SettingsTextField::Capability,
        Message::SettingsCapabilityLabel,
        Message::SettingsCapabilityLabel,
    ));
    nodes.push(apply_button(
        "settings/capability-save",
        Message::SettingsCapabilityApply,
        CAPABILITY_SAVE,
        document.status == CapabilityDocumentStatus::Edited,
    ));
    nodes
}

fn memory(props: &ViewProps, ui: Option<&CodePuppySettings>, projection: &MemoryProjectionView) -> Vec<Node> {
    let mut nodes = Vec::new();
    if let Some(ui) = ui {
        nodes.push(Node::Switch {
            key: "settings/memory-inject",
            message: Message::SettingsMemoryInject.key(),
            on: ui.memory.inject,
            command: MEMORY_INJECT_COMMAND,
        });
        let committed = ui.memory.max_items;
        nodes.push(listbox(
            MEMORY_LIMIT_KEY,
            Message::SettingsMemoryMaxItems,
            memory_limits(Some(committed))
                .into_iter()
                .map(|limit| {
                    Choice::text(
                        "settings/memory-max-items-option",
                        limit.to_string(),
                        limit == committed,
                        MEMORY_MAX_ITEMS.contains(&limit),
                    )
                })
                .collect(),
        ));
    }
    let status = projection.message().key();
    nodes.push(match projection.status {
        MemoryProjectionStatus::Synced | MemoryProjectionStatus::Pending => {
            Node::Notice { key: "settings/memory-status", message: status }
        }
        MemoryProjectionStatus::Conflict
        | MemoryProjectionStatus::NotSaved(_)
        | MemoryProjectionStatus::Unavailable(_) => Node::Alert { key: "settings/memory-status", message: status },
    });
    nodes.push(text_field(
        props,
        SettingsTextField::Memory,
        Message::SettingsMemoryText,
        Message::SettingsMemoryTextPlaceholder,
    ));
    nodes.push(Node::Row {
        key: "settings/memory-actions",
        children: vec![
            Node::Button {
                key: "settings/memory-save",
                message: Message::SettingsMemorySave.key(),
                command: MEMORY_SAVE,
                enabled: projection.can_save(),
            },
            Node::Button {
                key: "settings/memory-reload",
                message: Message::SettingsMemoryReload.key(),
                command: MEMORY_RELOAD,
                enabled: projection.status != MemoryProjectionStatus::Pending,
            },
        ],
    });
    if !projection.candidates.is_empty() {
        nodes.push(Node::ActionList {
            key: MEMORY_CANDIDATES_KEY,
            label_message: Message::SettingsMemoryCandidates.key(),
            buttons: MEMORY_CANDIDATE_BUTTONS.to_vec(),
            entries: projection.candidates.iter().map(|candidate| candidate.text.clone()).collect(),
            enabled: projection.can_save(),
        });
    }
    nodes
}

/// `provider/model` references of the new-chat list after "automatic", in order. A committed
/// reference the models domain no longer lists is kept visible (and chosen) as is.
fn new_chat_references(options: &[ModelOption], committed: &str) -> Vec<String> {
    let listed: Vec<String> = options.iter().map(|option| option.reference.clone()).collect();
    with_committed(&listed, committed)
}

/// Why the model of this window is paused, and the Code Puppy page that settles it.
fn credit_notice() -> [Node; 2] {
    [
        Node::Alert {
            key: "settings/models-needs-credit",
            message: Message::selected_invalid(SelectedInvalidReason::NeedsCredit).key(),
        },
        Node::Button {
            key: "settings/models-open-account",
            message: Command::SurfaceAccount.label().key(),
            command: Command::SurfaceAccount.id_str(),
            enabled: true,
        },
    ]
}

fn models(ui: &CodePuppySettings, options: &[ModelOption]) -> Vec<Node> {
    let committed = ui.models.new_chat.as_str();
    let mut choices = vec![Choice::message(
        "settings/new-chat-automatic",
        Message::SettingsNewChatModelAutomatic.key(),
        committed.is_empty(),
        true,
    )];
    for reference in new_chat_references(options, committed) {
        let listed = options.iter().find(|option| option.reference == reference);
        let name = listed.map_or_else(|| reference.clone(), |option| option.name.clone());
        choices.push(Choice::text("settings/new-chat-option", name, committed == reference, listed.is_some()));
    }
    let mut nodes = vec![listbox(NEW_CHAT_KEY, Message::SettingsNewChatModelLabel, choices)];
    // The committed model stays the user's choice while it cannot be used; the page says why, in the
    // words of the model picker.
    let reason = options.iter().find(|option| option.reference == committed).and_then(|option| option.unavailable);
    nodes.extend(reason.map(|reason| Node::Badge {
        key: NEW_CHAT_UNAVAILABLE_KEY,
        tone: Tone::Warning,
        label: ChoiceLabel::Message(Message::selected_invalid(reason).key()),
    }));
    nodes
}

fn notifications(ui: &CodePuppySettings) -> Vec<Node> {
    AlertKind::ALL
        .into_iter()
        .map(|kind| Node::Switch {
            key: kind.notify_key(),
            message: kind.notify_message().key(),
            on: kind.notified(&ui.notifications),
            command: kind.notify_command(),
        })
        .collect()
}

fn sounds(ui: &CodePuppySettings, options: &[String]) -> Vec<Node> {
    let mut nodes = Vec::new();
    for kind in AlertKind::ALL {
        let enabled = kind.sound_enabled(&ui.sounds);
        nodes.push(Node::Switch {
            key: kind.sound_switch_key(),
            message: kind.sound_switch_message().key(),
            on: enabled,
            command: kind.sound_command(),
        });
        let committed = kind.sound(&ui.sounds);
        nodes.push(listbox(
            kind.sound_list_key(),
            kind.sound_list_message(),
            with_committed(options, committed)
                .into_iter()
                .map(|sound| {
                    let selected = sound == committed;
                    let offered = options.contains(&sound);
                    Choice::text(kind.sound_option_key(), sound, selected, enabled && offered)
                })
                .collect(),
        ));
    }
    nodes
}

fn endpoints(props: &ViewProps, overrides: &EndpointOverridesV1) -> Vec<Node> {
    let manual = EndpointKind::ALL.into_iter().any(|kind| kind.get(overrides).is_some());
    let mut nodes =
        vec![Node::Notice { key: "settings/endpoints-intro", message: Message::SettingsEndpointsIntro.key() }];
    nodes.push(if manual {
        Node::Alert { key: "settings/endpoints-status", message: Message::SettingsEndpointsManual.key() }
    } else {
        Node::Notice { key: "settings/endpoints-status", message: Message::SettingsEndpointsDefault.key() }
    });
    for kind in EndpointKind::ALL {
        nodes.push(text_field(
            props,
            SettingsTextField::Endpoint(kind),
            kind.message(),
            Message::SettingsEndpointDefault,
        ));
    }
    nodes.push(apply_button(
        "settings/endpoints-apply",
        Message::SettingsEndpointsApply,
        ENDPOINTS_APPLY,
        !props.pending(EndpointKind::ALL.map(SettingsTextField::Endpoint)).is_empty(),
    ));
    nodes.push(Node::Button {
        key: "settings/endpoints-reset",
        message: Message::SettingsEndpointsReset.key(),
        command: ENDPOINTS_RESET,
        enabled: manual,
    });
    nodes
}

fn section_body(props: &ViewProps) -> Vec<Node> {
    let ui = props.settings.as_ref();
    match props.section {
        SettingsSectionTab::General => {
            let mut nodes = ui.map(|ui| general(props, ui)).unwrap_or_default();
            nodes.push(clear_controls(props));
            if props.keychain {
                nodes.push(Node::Notice { key: CLEAR_KEEPS_KEY, message: Message::SettingsClearKeepsKey.key() });
            }
            nodes
        }
        SettingsSectionTab::Appearance => appearance(props, ui),
        SettingsSectionTab::Keybinds => ui.map(|_| keybinds(&props.shortcuts)).unwrap_or_default(),
        SettingsSectionTab::Permissions => {
            // None of this is a preference: it stays when those cannot be read.
            let mut nodes = permissions(props);
            nodes.extend(props.capability.iter().flat_map(|document| capability(props, document)));
            nodes
        }
        SettingsSectionTab::Memory => memory(props, ui, &props.memory),
        SettingsSectionTab::Models => {
            let mut nodes: Vec<Node> = props.needs_credit.then(credit_notice).into_iter().flatten().collect();
            nodes.extend(ui.map(|ui| models(ui, &props.new_chat_options)).unwrap_or_default());
            nodes
        }
        SettingsSectionTab::Notifications => ui.map(notifications).unwrap_or_default(),
        SettingsSectionTab::Sounds => ui.map(|ui| sounds(ui, &props.sound_options)).unwrap_or_default(),
        SettingsSectionTab::Endpoints => {
            props.endpoints.as_ref().map(|overrides| endpoints(props, overrides)).unwrap_or_default()
        }
    }
}

/// The settings page.
pub fn view(props: &ViewProps) -> Node {
    let mut children = vec![Node::Heading { key: "settings/title", message: Message::SettingsTitle.key() }];
    children.extend(crate::health_notice(props.health));
    // Right below why the document cannot be used, whatever the section; at the end while it can.
    let repair = Node::Button {
        key: "settings/repair",
        message: Message::SettingsRepair.key(),
        command: Command::SettingsRepair.id_str(),
        enabled: repairable(props.health),
    };
    let at_the_end = if repairable(props.health) {
        children.push(repair);
        None
    } else {
        Some(repair)
    };
    children.push(Node::Section {
        key: props.section.section_key(),
        title_message: props.section.message().key(),
        children: section_body(props),
    });
    if let Some(revision) = &props.revision {
        children.push(Node::Text { key: "settings/revision", text: revision.clone() });
    }
    if let Some(reason) = props.last_error {
        children.push(Node::Alert { key: "settings/error", message: reason.key() });
    }
    children.extend(at_the_end);
    Node::Column { key: "settings/root", children }
}

/// Repair rebuilds an unusable document; it is offered only then.
const fn repairable(health: DocumentHealth) -> bool {
    matches!(health, DocumentHealth::UiInvalid | DocumentHealth::Corrupt)
}

fn command_action(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    if Command::from_id_str(id) == Some(Command::SettingsRepair) {
        return repairable(props.health).then_some(FeatureAction::Repair);
    }
    if Command::from_id_str(id) == Some(Command::SurfaceAccount) {
        return props.needs_credit.then_some(FeatureAction::OpenAccount);
    }
    match id {
        CLEAR_CREDENTIALS => return (!props.clearing).then_some(FeatureAction::ClearCredentials),
        CLEAR_DATA => return (!props.clearing).then_some(FeatureAction::ClearData),
        CAPABILITY_SAVE => {
            let edited = props.capability.as_ref().filter(|doc| doc.status == CapabilityDocumentStatus::Edited);
            return edited.map(|document| FeatureAction::SaveCapability(document.text.clone()));
        }
        MEMORY_SAVE => {
            return props.memory.can_save().then(|| FeatureAction::SaveMemory(props.memory.text.clone()));
        }
        MEMORY_RELOAD => {
            return (props.memory.status != MemoryProjectionStatus::Pending).then_some(FeatureAction::ReloadMemory);
        }
        ENDPOINTS_RESET => {
            let overrides = props.endpoints.as_ref()?;
            let manual = EndpointKind::ALL.into_iter().any(|kind| kind.get(overrides).is_some());
            return manual.then_some(FeatureAction::ResetEndpoints);
        }
        OPEN_FILES_WITH_APPLY => return applied(props.pending([SettingsTextField::OpenFilesWith])),
        FONTS_APPLY => return applied(props.pending(FONT_FIELDS)),
        FONT_SIZE_DECREASE => return props.stepped_font_size(-1).map(FeatureAction::SetFontSize),
        FONT_SIZE_INCREASE => return props.stepped_font_size(1).map(FeatureAction::SetFontSize),
        ENDPOINTS_APPLY => return applied(props.pending(EndpointKind::ALL.map(SettingsTextField::Endpoint))),
        _ => {}
    }
    let ui = props.settings.as_ref()?;
    if let Some(toggle) = GeneralToggle::ALL.into_iter().find(|toggle| toggle.command() == id) {
        return Some(FeatureAction::SetGeneral(toggle, !toggle.get(&ui.general)));
    }
    if let Some(kind) = AlertKind::ALL.into_iter().find(|kind| kind.notify_command() == id) {
        return Some(FeatureAction::SetNotification(kind, !kind.notified(&ui.notifications)));
    }
    if let Some(kind) = AlertKind::ALL.into_iter().find(|kind| kind.sound_command() == id) {
        return Some(FeatureAction::SetSoundEnabled(kind, !kind.sound_enabled(&ui.sounds)));
    }
    match id {
        MEMORY_INJECT_COMMAND => Some(FeatureAction::SetMemoryInject(!ui.memory.inject)),
        KEYBINDS_RESET => props.shortcuts.has_overrides().then_some(FeatureAction::ResetKeybinds),
        FONTS_RESET => {
            FontSlot::ALL.into_iter().any(|slot| !slot.value(ui).is_empty()).then_some(FeatureAction::ResetFonts)
        }
        OPEN_FILES_WITH_RESET => {
            (!ui.general.open_files_with.is_empty()).then(|| FeatureAction::SetOpenFilesWith(String::new()))
        }
        _ => None,
    }
}

fn applied(fields: Vec<(SettingsTextField, String)>) -> Option<FeatureAction> {
    (!fields.is_empty()).then_some(FeatureAction::ApplyText(fields))
}

/// The candidate action of button `index` in the candidate list (confirm, then dismiss, per entry).
fn candidate_action(props: &ViewProps, index: usize) -> Option<FeatureAction> {
    if !props.memory.can_save() {
        return None;
    }
    let width = MEMORY_CANDIDATE_BUTTONS.len();
    let candidate = props.memory.candidates.get(index / width)?;
    Some(match index % width {
        0 => FeatureAction::ConfirmMemoryCandidate(candidate.id.clone()),
        _ => FeatureAction::DismissMemoryCandidate(candidate.id.clone()),
    })
}

fn choose_action(props: &ViewProps, listbox: &str, index: usize) -> Option<FeatureAction> {
    match listbox {
        TABS_KEY => return SettingsSectionTab::ALL.get(index).copied().map(FeatureAction::SelectSection),
        THEME_KEY => return ThemeChoice::ALL.get(index).copied().map(FeatureAction::SetTheme),
        MEMORY_CANDIDATES_KEY => return candidate_action(props, index),
        SAVED_RULES => return props.saved_rules.get(index).cloned().map(FeatureAction::RevokeRule),
        _ => {}
    }
    let ui = props.settings.as_ref()?;
    match listbox {
        FOLLOWUP_KEY => FOLLOWUPS.get(index).copied().map(FeatureAction::SetFollowup),
        TITLEBAR_KEY => TITLEBARS.get(index).copied().map(FeatureAction::SetTitlebar),
        MEMORY_LIMIT_KEY => memory_limits(Some(ui.memory.max_items))
            .get(index)
            .copied()
            .filter(|limit| MEMORY_MAX_ITEMS.contains(limit))
            .map(FeatureAction::SetMemoryMaxItems),
        NEW_CHAT_KEY if index == 0 => Some(FeatureAction::SetNewChatModel(String::new())),
        NEW_CHAT_KEY => {
            let reference =
                new_chat_references(&props.new_chat_options, &ui.models.new_chat).get(index.checked_sub(1)?)?.clone();
            props
                .new_chat_options
                .iter()
                .any(|option| option.reference == reference)
                .then_some(FeatureAction::SetNewChatModel(reference))
        }
        _ => {
            let kind = AlertKind::ALL.into_iter().find(|kind| kind.sound_list_key() == listbox)?;
            let sound = with_committed(&props.sound_options, kind.sound(&ui.sounds)).get(index)?.clone();
            (kind.sound_enabled(&ui.sounds) && props.sound_options.contains(&sound))
                .then_some(FeatureAction::SetSound(kind, sound))
        }
    }
}

/// The action a rendered control of the page asks for, or `None` when the intent is not
/// this page's or the control is disabled.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Command(id) => command_action(props, id),
        UiIntent::Choose { listbox, index } => choose_action(props, listbox, index),
        UiIntent::Placed { .. } | UiIntent::Terminal { .. } | UiIntent::Diff { .. } => None,
    }
}

#[cfg(test)]
mod tests;
