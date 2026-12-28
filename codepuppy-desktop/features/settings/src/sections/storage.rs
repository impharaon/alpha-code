//! 本机存储 on the page 存储与记忆: how much the application keeps on this computer, by kind, and the button that frees
//! what no extension needs any more.

use codepuppy_ui::components::{Button, SettingGroup, SettingRow, Stack, StackedMeter, Text};
use codepuppy_ui::{IconName, Message, nodes};

use super::runtimes::size;
use crate::full::{FeatureAction, ViewProps};

const CHECK: &str = "settings.storage.check";
const FREE: &str = "settings.storage.free";

/// What the application keeps on this computer, and what is said of the contents of the extensions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageView {
    /// How many bytes each kind takes, in the order of the page; `None` before anybody looked.
    pub kinds: Option<Vec<(Message, u64)>>,
    pub said: String,
    pub is_checking: bool,
    pub is_freeing: bool,
    /// Something is there to be freed.
    pub can_free: bool,
}

impl StorageView {
    const fn is_busy(&self) -> bool {
        self.is_checking || self.is_freeing
    }
}

pub(super) fn contents() -> Vec<Message> {
    vec![Message::SettingsStorage, Message::SettingsStorageUnneeded]
}

/// The card of the page; `None` where nobody knows the folders.
pub(super) fn card(props: &ViewProps) -> Option<SettingGroup> {
    let storage = props.storage.as_ref()?;
    let total =
        storage.kinds.as_ref().map(|kinds| kinds.iter().fold(0, |total: u64, (_, bytes)| total.saturating_add(*bytes)));
    let meter = storage.kinds.as_ref().zip(total).map(|(kinds, total)| {
        let meter = StackedMeter::new("settings/storage-usage", Message::SettingsStorageUsage, total).in_columns();
        let meter = kinds.iter().fold(meter, |meter, (kind, bytes)| meter.part(*kind, *bytes, size(*bytes)));
        Stack::column("settings/storage-kinds").padding([16, 16, 14, 16]).children(nodes![meter]).into()
    });
    let check =
        Button::ghost("settings/storage-check", Message::SettingsStorageCheck).icon(IconName::Refresh).press(CHECK);
    let nothing = (!storage.can_free && !storage.is_busy()).then_some(Message::SettingsStorageNothing);
    let free = Button::new("settings/storage-free", Message::SettingsStorageFree).press(FREE).blocked(nothing);
    let row = SettingRow::new("settings/storage-unneeded", Message::SettingsStorageUnneeded)
        .description(storage.said.clone())
        .control(nodes![
            check.sm().busy(storage.is_checking).enabled(!storage.is_busy()),
            free.sm().busy(storage.is_freeing).enabled(!storage.is_busy()),
        ]);
    let total = total.map(|total| Text::new("settings/storage-total", size(total)).secondary().digits().into());
    let group = SettingGroup::new("settings/storage", Message::SettingsStorage).actions(total.into_iter().collect());
    Some(group.children(meter.into_iter().chain(nodes![row]).collect()))
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    let storage = props.storage.as_ref().filter(|storage| !storage.is_busy())?;
    match id {
        CHECK => Some(FeatureAction::CheckStorage),
        FREE => storage.can_free.then_some(FeatureAction::FreeStorage),
        _ => None,
    }
}
