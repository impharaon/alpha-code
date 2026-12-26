//! 外观: light and dark.

use codepuppy_ui::components::{Item, SaveStatus, Segmented, SettingGroup, SettingRow};
use codepuppy_ui::{IconName, Message, Node, ThemeChoice, nodes};

use crate::DocumentHealth;
use crate::full::{FeatureAction, ViewProps};

const THEME_KEY: &str = "settings/theme";
/// In the order they stand in.
const THEMES: [(ThemeChoice, IconName); 3] = [
    (ThemeChoice::Light, IconName::Sun),
    (ThemeChoice::Dark, IconName::Moon),
    (ThemeChoice::System, IconName::Monitor),
];

pub(super) fn contents() -> Vec<Message> {
    vec![Message::SettingsThemeLabel]
}

/// The look, which can be picked while the settings cannot be used: it holds for this window then, and says so.
pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    let saved = props.settings.as_ref().filter(|_| props.health == DocumentHealth::Healthy);
    let saved = saved.map(|ui| ui.appearance.color_scheme);
    let unsaved = props.unsaved_scheme.filter(|_| saved.is_none());
    let scheme = saved.or(unsaved).unwrap_or_default();
    let label = Message::SettingsThemeLabel;
    let choices = THEMES.map(|(choice, icon)| Item::new(Message::theme_choice(choice)).icon(icon));
    let chosen = THEMES.iter().position(|(choice, _)| *choice == scheme);
    // In a window that was switched for now, a press on the scheme that is saved ends that.
    let control = Segmented::new(THEME_KEY, label, choices, chosen).repeating();
    let mut row = SettingRow::new("settings/theme:row", label).control(nodes![control]);
    if unsaved.is_some() {
        row = row.status(SaveStatus::Error).error(Message::SettingsThemeUnsaved);
    }
    nodes![SettingGroup::new("settings/looks", Message::SettingsGroupInterface).children(nodes![row])]
}

pub(super) fn choose(list: &str, index: usize) -> Option<FeatureAction> {
    let (scheme, _) = THEMES.get(index).filter(|_| list == THEME_KEY)?;
    Some(FeatureAction::SetTheme(*scheme))
}
