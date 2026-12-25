//! `UserSettingsV1` and the settings submission contract (design §4.7). Field names and
//! defaults mirror `CODEPUPPY_SETTINGS_DEFAULTS` and `settings.example.json` exactly.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::primitives::{MutationFailure, RevisionToken};
use crate::session::PromptDelivery;
use crate::storage::StorageFailure;

const fn yes() -> bool {
    true
}

/// Where the mobile title bar sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TitlebarPosition {
    Top,
    Bottom,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneralSettings {
    pub auto_save: bool,
    pub release_notes: bool,
    /// Delivery used when sending while an answer is still running.
    pub followup: PromptDelivery,
    pub show_file_tree: bool,
    pub show_navigation: bool,
    pub show_search: bool,
    pub show_status: bool,
    pub show_terminal: bool,
    pub show_reasoning_summaries: bool,
    pub shell_tool_parts_expanded: bool,
    pub edit_tool_parts_expanded: bool,
    #[serde(default = "yes")]
    pub show_session_progress_bar: bool,
    pub show_custom_agents: bool,
    /// Editor bundle id used to open files; empty means the system default.
    pub open_files_with: String,
    pub mobile_titlebar_position: TitlebarPosition,
    #[serde(default)]
    pub should_display_tabs_toast: bool,
}

/// Light or dark, as the user picked it; `System` follows the operating system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    #[default]
    System,
    Light,
    Dark,
}

impl ColorScheme {
    pub const ALL: [ColorScheme; 3] = [ColorScheme::System, ColorScheme::Light, ColorScheme::Dark];

    /// Whether it is dark now: `System` follows `system_dark`, the others ignore it.
    pub const fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }

    /// The explicit scheme opposite to the one in effect, as a "toggle theme" command picks it.
    pub const fn toggled(self, system_dark: bool) -> ColorScheme {
        if self.is_dark(system_dark) { Self::Light } else { Self::Dark }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceSettings {
    pub font_size: u32,
    pub mono: String,
    pub sans: String,
    pub terminal: String,
    #[serde(default)]
    pub color_scheme: ColorScheme,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionSettings {
    pub auto_approve: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySettings {
    pub inject: bool,
    pub max_items: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSettings {
    /// New-chat default as `provider/model`; empty means automatic.
    pub new_chat: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationSettings {
    pub agent: bool,
    pub permissions: bool,
    pub errors: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundSettings {
    pub agent_enabled: bool,
    pub agent: String,
    pub permissions_enabled: bool,
    pub permissions: String,
    pub errors_enabled: bool,
    pub errors: String,
}

/// The eight preference groups of the `ui` section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodePuppySettings {
    pub general: GeneralSettings,
    pub appearance: AppearanceSettings,
    pub keybinds: BTreeMap<String, String>,
    pub permissions: PermissionSettings,
    pub memory: MemorySettings,
    pub models: ModelSettings,
    pub notifications: NotificationSettings,
    pub sounds: SoundSettings,
}

impl Default for CodePuppySettings {
    fn default() -> Self {
        Self {
            general: GeneralSettings {
                auto_save: true,
                release_notes: true,
                followup: PromptDelivery::Queue,
                show_file_tree: false,
                show_navigation: false,
                show_search: false,
                show_status: false,
                show_terminal: false,
                show_reasoning_summaries: false,
                shell_tool_parts_expanded: false,
                edit_tool_parts_expanded: false,
                show_session_progress_bar: true,
                show_custom_agents: false,
                open_files_with: String::new(),
                mobile_titlebar_position: TitlebarPosition::Top,
                should_display_tabs_toast: false,
            },
            appearance: AppearanceSettings {
                font_size: 14,
                mono: String::new(),
                sans: String::new(),
                terminal: String::new(),
                color_scheme: ColorScheme::System,
            },
            keybinds: BTreeMap::new(),
            permissions: PermissionSettings { auto_approve: false },
            memory: MemorySettings { inject: true, max_items: 5 },
            models: ModelSettings { new_chat: String::new() },
            notifications: NotificationSettings { agent: true, permissions: true, errors: false },
            sounds: SoundSettings {
                agent_enabled: true,
                agent: String::from("staplebops-01"),
                permissions_enabled: true,
                permissions: String::from("staplebops-02"),
                errors_enabled: true,
                errors: String::from("nope-03"),
            },
        }
    }
}

/// Document version marker; only `1` is accepted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct SettingsDocumentVersion;

/// The document carried a version other than `1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("unsupported settings document version {0}")]
pub struct UnsupportedSettingsVersion(pub u8);

impl TryFrom<u8> for SettingsDocumentVersion {
    type Error = UnsupportedSettingsVersion;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value == 1 { Ok(Self) } else { Err(UnsupportedSettingsVersion(value)) }
    }
}

impl From<SettingsDocumentVersion> for u8 {
    fn from(_: SettingsDocumentVersion) -> Self {
        1
    }
}

/// One configured WSL server (R1: replaces `wslServers: unknown[]`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WslServerConfigV1 {
    pub id: String,
    pub distro: String,
}

/// `desktop` section: each field is committed by its own requester (window, server, WSL).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSettingsSection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_server_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wsl_servers: Option<Vec<WslServerConfigV1>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinch_zoom_enabled: Option<bool>,
}

/// An update downloaded and ready to install.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterReadyRecord {
    pub version: String,
}

/// `updater` section, written only by the background updater through the settings queue.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterPersistentStateV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<UpdaterReadyRecord>,
}

/// `endpoints` section: values the user pinned manually; login discovery never backfills it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointOverridesV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<String>,
}

/// The single preferences document of a channel data root.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserSettingsV1 {
    pub v: SettingsDocumentVersion,
    #[serde(default)]
    pub ui: CodePuppySettings,
    #[serde(default)]
    pub desktop: DesktopSettingsSection,
    #[serde(default)]
    pub updater: UpdaterPersistentStateV1,
    #[serde(default)]
    pub endpoints: EndpointOverridesV1,
}

/// Current UI preferences with their opaque compare-and-set revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsAuthority {
    pub value: CodePuppySettings,
    pub revision: RevisionToken,
}

/// Closed failure codes of a settings submission (recovery table `SettingsWriteResult`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "kebab-case")]
pub enum SettingsWriteError {
    #[error("the submitted value is invalid")]
    InvalidInput,
    #[error("the current document could not be read")]
    ReadFailed,
    #[error("the expected revision is stale")]
    RevisionConflict,
    #[error("the document could not be written")]
    WriteFailed,
}

/// A committed submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsWriteSuccess {
    pub authority: SettingsAuthority,
    pub changed: bool,
}

/// A refused submission, with the authoritative state when it is known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsWriteRejection {
    pub code: SettingsWriteError,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authoritative: Option<SettingsAuthority>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<RevisionToken>,
    /// What the disk said, when it was the disk. It stays in this process: a submission from anywhere else
    /// hears one of the closed codes.
    #[serde(skip)]
    pub failure: Option<MutationFailure<StorageFailure>>,
}

/// Outcome of a settings submission.
pub type SettingsWriteResult = Result<SettingsWriteSuccess, SettingsWriteRejection>;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn version_marker_accepts_only_one() {
        let document: UserSettingsV1 = serde_json::from_str(r#"{"v":1}"#).unwrap();
        assert_eq!(document, UserSettingsV1::default());
        assert!(serde_json::from_str::<UserSettingsV1>(r#"{"v":2}"#).is_err());
        assert!(serde_json::from_str::<UserSettingsV1>(r#"{}"#).is_err());
    }

    #[test]
    fn write_error_codes_match_the_recovery_table() {
        let codes: Vec<String> = [
            SettingsWriteError::InvalidInput,
            SettingsWriteError::ReadFailed,
            SettingsWriteError::RevisionConflict,
            SettingsWriteError::WriteFailed,
        ]
        .iter()
        .map(|code| serde_json::to_string(code).unwrap())
        .collect();
        assert_eq!(codes, ["\"invalid-input\"", "\"read-failed\"", "\"revision-conflict\"", "\"write-failed\""]);
    }

    #[test]
    fn optional_sections_are_omitted_when_empty() {
        let text = serde_json::to_string(&DesktopSettingsSection::default()).unwrap();
        assert_eq!(text, "{}");
        let pinned = EndpointOverridesV1 {
            platform: Some(String::from("https://example.test")),
            ..EndpointOverridesV1::default()
        };
        assert_eq!(serde_json::to_string(&pinned).unwrap(), r#"{"platform":"https://example.test"}"#);
    }
}
