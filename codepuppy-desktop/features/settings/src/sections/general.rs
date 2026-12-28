//! 常规: how the application behaves, and its language, its font size and the editor files are opened with.

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::GeneralSettings;
use codepuppy_ui::components::{Item, Mark, NumberStepper, Segmented, Select, SettingGroup, SettingRow};
use codepuppy_ui::{Locale, Message, Node, nodes};

use crate::FONT_SIZES;
use crate::full::{FeatureAction, ViewProps};

pub(crate) const FOLLOWUP_KEY: &str = "settings/followup";
pub(crate) const LANGUAGE_KEY: &str = "settings/language";
pub(crate) const FONT_SIZE_KEY: &str = "settings/font-size";
pub(crate) const OPEN_FILES_WITH_KEY: &str = "settings/open-files-with";
const FOLLOWUPS: [PromptDelivery; 2] = [PromptDelivery::Queue, PromptDelivery::Steer];

/// An on/off field of the general group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GeneralToggle {
    ShowCustomAgents,
    ReleaseNotes,
}

impl GeneralToggle {
    pub const ALL: [GeneralToggle; 2] = [GeneralToggle::ShowCustomAgents, GeneralToggle::ReleaseNotes];

    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::ShowCustomAgents => "settings/show-custom-agents",
            Self::ReleaseNotes => "settings/release-notes",
        }
    }

    /// Command id of the field's switch.
    pub const fn command(self) -> &'static str {
        match self {
            Self::ShowCustomAgents => "settings.show-custom-agents",
            Self::ReleaseNotes => "settings.release-notes",
        }
    }

    const fn message(self) -> Message {
        match self {
            Self::ShowCustomAgents => Message::SettingsShowCustomAgents,
            Self::ReleaseNotes => Message::SettingsReleaseNotes,
        }
    }

    const fn description(self) -> Option<Message> {
        match self {
            Self::ShowCustomAgents => Some(Message::SettingsShowCustomAgentsHint),
            Self::ReleaseNotes => None,
        }
    }

    /// The field's committed value.
    pub const fn get(self, general: &GeneralSettings) -> bool {
        match self {
            Self::ShowCustomAgents => general.show_custom_agents,
            Self::ReleaseNotes => general.release_notes,
        }
    }

    pub(crate) fn slot(self, general: &mut GeneralSettings) -> &mut bool {
        match self {
            Self::ShowCustomAgents => &mut general.show_custom_agents,
            Self::ReleaseNotes => &mut general.release_notes,
        }
    }
}

pub(super) fn contents() -> Vec<Message> {
    let mut contents = vec![Message::SettingsFollowupLabel];
    contents.extend(GeneralToggle::ALL.into_iter().map(GeneralToggle::message));
    contents.extend([Message::SettingsLanguage, Message::SettingsFontSizeLabel, Message::SettingsOpenFilesWith]);
    contents
}

/// The controls whose rows say how their last change went.
pub(super) fn saving_rows() -> impl Iterator<Item = &'static str> {
    let rows = [FOLLOWUP_KEY, LANGUAGE_KEY, FONT_SIZE_KEY, OPEN_FILES_WITH_KEY];
    GeneralToggle::ALL.into_iter().map(GeneralToggle::key).chain(rows)
}

/// The language, which has a place of its own: it can be picked while the settings cannot be read.
fn language(props: &ViewProps) -> Node {
    let label = Message::SettingsLanguage;
    let chosen = Locale::ALL.into_iter().position(|locale| locale == props.language);
    let names = Locale::ALL.map(|locale| Item::new(locale.own_name().to_owned()));
    let list = Select::new(LANGUAGE_KEY, label, names, chosen).label_hidden();
    props.saving(LANGUAGE_KEY, SettingRow::new("settings/language:row", label).control(nodes![list])).into()
}

fn font_size(props: &ViewProps, size: u32) -> Node {
    let points = |size: u32| i32::try_from(size).unwrap_or(i32::MAX);
    let label = Message::SettingsFontSizeLabel;
    let bounds = points(*FONT_SIZES.start())..=points(*FONT_SIZES.end());
    let number = NumberStepper::new(FONT_SIZE_KEY, label, points(size), bounds).unit(String::from("px"));
    props.saving(FONT_SIZE_KEY, SettingRow::new("settings/font-size:row", label).control(nodes![number])).into()
}

/// The default of the system and the editors there are, by their names and icons.
fn open_files_with(props: &ViewProps, chosen: &str) -> Node {
    let label = Message::SettingsOpenFilesWith;
    let editors = props.editors.iter().map(|editor| {
        let item = Item::new(editor.name.to_owned());
        match &editor.icon {
            Some(icon) => item.mark(Mark::Picture(icon.clone())),
            None => item,
        }
    });
    let choices = std::iter::once(Item::new(Message::SettingsOpenFilesWithDefault)).chain(editors);
    let chosen = match chosen {
        "" => Some(0),
        chosen => props.editors.iter().position(|editor| editor.id == chosen).map(|index| index + 1),
    };
    let list = Select::new(OPEN_FILES_WITH_KEY, label, choices, chosen).label_hidden();
    let row = SettingRow::new("settings/open-files-with:row", label).control(nodes![list]);
    props.saving(OPEN_FILES_WITH_KEY, row).into()
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    let interface = |rows| SettingGroup::new("settings/interface", Message::SettingsGroupInterface).children(rows);
    let Some(ui) = &props.settings else { return nodes![interface(vec![language(props)])] };
    let general = &ui.general;
    let chosen = FOLLOWUPS.iter().position(|delivery| *delivery == general.followup);
    let label = Message::SettingsFollowupLabel;
    let followup = Segmented::new(FOLLOWUP_KEY, label, FOLLOWUPS.map(Message::followup), chosen);
    let followup = SettingRow::new("settings/followup:row", label).control(nodes![followup]);
    let mut behaviour = vec![props.saving(FOLLOWUP_KEY, followup).into()];
    behaviour.extend(GeneralToggle::ALL.into_iter().map(|toggle| {
        let row = SettingRow::switch(toggle.key(), toggle.message(), toggle.get(general), toggle.command());
        props.saving(toggle.key(), row.description(toggle.description())).into()
    }));
    let rows = vec![
        language(props),
        font_size(props, ui.appearance.font_size),
        open_files_with(props, &general.open_files_with),
    ];
    nodes![
        SettingGroup::new("settings/behaviour", Message::SettingsGroupBehaviour).children(behaviour),
        interface(rows),
    ]
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    let general = &props.settings.as_ref()?.general;
    let toggle = GeneralToggle::ALL.into_iter().find(|toggle| toggle.command() == id)?;
    Some(FeatureAction::SetGeneral(toggle, !toggle.get(general)))
}

pub(super) fn choose(props: &ViewProps, list: &str, index: usize) -> Option<FeatureAction> {
    if list == LANGUAGE_KEY {
        return Locale::ALL.get(index).copied().map(FeatureAction::SetLanguage);
    }
    props.settings.as_ref()?;
    match list {
        FOLLOWUP_KEY => FOLLOWUPS.get(index).copied().map(FeatureAction::SetFollowup),
        FONT_SIZE_KEY => FONT_SIZES.into_iter().nth(index).map(FeatureAction::SetFontSize),
        OPEN_FILES_WITH_KEY => match index.checked_sub(1) {
            None => Some(FeatureAction::SetOpenFilesWith(String::new())),
            Some(index) => props.editors.get(index).map(|editor| FeatureAction::SetOpenFilesWith(editor.id.to_owned())),
        },
        _ => None,
    }
}
