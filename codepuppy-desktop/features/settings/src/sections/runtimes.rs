//! 运行环境: the parts of this computer the application runs on, and which build of it this is.

use codepuppy_ui::components::{
    Align, Button, Glyph, KeyValueList, LogoSize, SettingGroup, SettingRow, Stack, Status, StatusMark,
};
use codepuppy_ui::{IconName, Message, Node, nodes};

use crate::full::{FeatureAction, ViewProps};

const CHECK: &str = "settings.version.check";
const COPY: &str = "settings.version.copy";

/// The build that runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VersionView {
    /// Its number and its channel.
    pub application: String,
    /// When it was built, and the system it runs on.
    pub build: String,
    pub engine: String,
    /// All of it was put on the clipboard a moment ago.
    pub is_copied: bool,
}

pub(super) fn contents() -> Vec<Message> {
    vec![Message::SettingsWsl]
}

/// The Linux subsystem of Windows, on a system that has none.
fn wsl() -> SettingRow {
    let state = StatusMark::new("settings/wsl-state", Status::Idle).label(Message::SettingsRuntimeUnsupported).pill();
    SettingRow::new("settings/wsl", Message::SettingsWsl)
        .lead(nodes![Glyph::new("settings/wsl-mark", IconName::Server).framed(LogoSize::Small).quiet()])
        .badge(nodes![state])
        .description(Message::SettingsWslOnlyThere)
}

fn version(version: &VersionView) -> SettingGroup {
    let facts = KeyValueList::new("settings/version-facts")
        .item(String::from("Code Puppy"), version.application.clone())
        .item(Message::SettingsVersionBuild, version.build.clone())
        .item(Message::SettingsVersionEngine, version.engine.clone());
    let check = Button::ghost("settings/updates-check", Message::AccountMenuUpdates).icon(IconName::Refresh);
    let (word, mark) = if version.is_copied {
        (Message::AccountMenuCopied, IconName::Check)
    } else {
        (Message::CommonCopy, IconName::Copy)
    };
    let copy = Button::ghost("settings/version-copy", word).icon(mark);
    let facts = Stack::column("settings/version-words").grow().children(nodes![facts]);
    let row = Stack::row("settings/version-row").gap(12).align(Align::Start).one_line();
    let row = row.children(nodes![facts, check.sm().press(CHECK), copy.sm().press(COPY)]);
    SettingGroup::new("settings/version", Message::SettingsGroupVersion).padded().children(nodes![row])
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    let runtimes = || SettingGroup::new("settings/runtimes", None::<Message>).children(nodes![wsl()]).into();
    (!props.has_wsl).then(runtimes).into_iter().chain([version(&props.version).into()]).collect()
}

pub(super) fn command(id: &str) -> Option<FeatureAction> {
    match id {
        CHECK => Some(FeatureAction::CheckForUpdates),
        COPY => Some(FeatureAction::CopyVersion),
        _ => None,
    }
}
