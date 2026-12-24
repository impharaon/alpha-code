//! 外观: light and dark, and the fonts.

use codepuppy_contracts::settings::CodePuppySettings;
use codepuppy_ui::components::{Button, Item, SaveStatus, Segmented, SettingGroup, SettingRow};
use codepuppy_ui::{IconName, Message, Node, ThemeChoice, nodes};

use crate::full::{FeatureAction, SettingsTextField, ViewProps, text_field};

const THEME_KEY: &str = "settings/theme";
/// In the order they stand in.
const THEMES: [(ThemeChoice, IconName); 3] = [
    (ThemeChoice::Light, IconName::Sun),
    (ThemeChoice::Dark, IconName::Moon),
    (ThemeChoice::System, IconName::Monitor),
];
const FONTS_APPLY: &str = "settings.fonts.apply";
const FONTS_RESET: &str = "settings.fonts.reset";
const FONT_SIZE_DECREASE: &str = "settings.font-size.decrease";
const FONT_SIZE_INCREASE: &str = "settings.font-size.increase";
/// What the apply button of the fonts applies, in field order.
const FONT_FIELDS: [SettingsTextField; 4] = [
    SettingsTextField::FontSize,
    SettingsTextField::Font(FontSlot::Sans),
    SettingsTextField::Font(FontSlot::Mono),
    SettingsTextField::Font(FontSlot::Terminal),
];

/// A font family field of the appearance group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FontSlot {
    Sans,
    Mono,
    Terminal,
}

impl FontSlot {
    pub const ALL: [FontSlot; 3] = [FontSlot::Sans, FontSlot::Mono, FontSlot::Terminal];

    pub(crate) const fn key(self) -> &'static str {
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

    pub(crate) fn slot(self, ui: &mut CodePuppySettings) -> &mut String {
        match self {
            Self::Sans => &mut ui.appearance.sans,
            Self::Mono => &mut ui.appearance.mono,
            Self::Terminal => &mut ui.appearance.terminal,
        }
    }

    pub(crate) fn value(self, ui: &CodePuppySettings) -> &str {
        match self {
            Self::Sans => &ui.appearance.sans,
            Self::Mono => &ui.appearance.mono,
            Self::Terminal => &ui.appearance.terminal,
        }
    }
}

pub(super) fn contents() -> Vec<Message> {
    let fonts = FontSlot::ALL.into_iter().map(FontSlot::message);
    [Message::SettingsThemeLabel, Message::SettingsFontSizeLabel].into_iter().chain(fonts).collect()
}

/// The look, which can be picked while the settings cannot be read: it holds for this window then, and says so.
fn theme(props: &ViewProps) -> Node {
    let saved = props.settings.as_ref().map(|ui| ui.appearance.color_scheme);
    let unsaved = props.unsaved_scheme.filter(|_| saved.is_none());
    let scheme = saved.or(unsaved).unwrap_or_default();
    let label = Message::SettingsThemeLabel;
    let choices = THEMES.map(|(choice, icon)| Item::new(Message::theme_choice(choice)).icon(icon));
    let chosen = THEMES.iter().position(|(choice, _)| *choice == scheme);
    // In a window that was switched for now, a press on the scheme that is saved ends that.
    let control = Segmented::new(THEME_KEY, label, choices, chosen).repeating();
    let row = SettingRow::new("settings/theme:row", label).control(nodes![control]);
    if unsaved.is_some() {
        row.status(SaveStatus::Error).error(Message::SettingsThemeUnsaved).into()
    } else {
        row.into()
    }
}

/// The font size as a number to type over, between a step down and a step up.
fn font_size(props: &ViewProps) -> Node {
    let step = |key, words: Message, command, by| {
        let to = props.stepped_font_size(by);
        Button::new(key, words).sm().press(command).enabled(!to.is_none())
    };
    let label = Message::SettingsFontSizeLabel;
    SettingRow::new("settings/font-size:row", label)
        .control(nodes![
            step("settings/font-size-decrease", Message::SettingsFontSizeDecrease, FONT_SIZE_DECREASE, -1),
            text_field(props, SettingsTextField::FontSize, label, Message::SettingsFontSizeRange),
            step("settings/font-size-increase", Message::SettingsFontSizeIncrease, FONT_SIZE_INCREASE, 1),
        ])
        .into()
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    let interface = SettingGroup::new("settings/looks", Message::SettingsGroupInterface).children(vec![theme(props)]);
    let Some(ui) = &props.settings else { return nodes![interface] };
    let mut rows = vec![font_size(props)];
    rows.extend(FontSlot::ALL.into_iter().map(|slot| {
        let field = text_field(props, SettingsTextField::Font(slot), slot.message(), Message::SettingsFontDefault);
        SettingRow::new(format!("{}:row", slot.key()), slot.message()).control(vec![field]).into()
    }));
    let is_default = FontSlot::ALL.into_iter().all(|slot| slot.value(ui).is_empty());
    let actions = nodes![
        Button::ghost("settings/fonts-reset", Message::SettingsFontReset).sm().press(FONTS_RESET).enabled(!is_default),
        Button::new("settings/fonts-apply", Message::SettingsFontsApply)
            .sm()
            .press(FONTS_APPLY)
            .enabled(!props.pending(FONT_FIELDS).is_empty()),
    ];
    let fonts = SettingGroup::new("settings/fonts", Message::SettingsGroupFonts).children(rows).actions(actions);
    nodes![interface, fonts]
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    match id {
        FONTS_APPLY => FeatureAction::applying(props.pending(FONT_FIELDS)),
        FONT_SIZE_DECREASE => props.stepped_font_size(-1).map(FeatureAction::SetFontSize),
        FONT_SIZE_INCREASE => props.stepped_font_size(1).map(FeatureAction::SetFontSize),
        FONTS_RESET => {
            let ui = props.settings.as_ref()?;
            FontSlot::ALL.into_iter().any(|slot| !slot.value(ui).is_empty()).then_some(FeatureAction::ResetFonts)
        }
        _ => None,
    }
}

pub(super) fn choose(list: &str, index: usize) -> Option<FeatureAction> {
    let (scheme, _) = THEMES.get(index).filter(|_| list == THEME_KEY)?;
    Some(FeatureAction::SetTheme(*scheme))
}
