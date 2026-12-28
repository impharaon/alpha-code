//! 快捷键: the shortcuts that can be set, in the groups of `keybinds.ts`. One is recorded by pressing its keys:
//! the page says what it hears, the application hears it.

use codepuppy_ui::components::{Button, IconButton, SettingGroup, SettingRow, ShortcutField};
use codepuppy_ui::host::KeyPlatform;
use codepuppy_ui::{
    ChoiceLabel, Command, I18nCatalog, IconName, Message, Node, ShortcutReport, UiIntent, nodes, same_chord,
};

use crate::full::{FeatureAction, ViewProps};

const KEYBINDS_RESET: &str = "settings.keybinds.reset";
/// The fields and the buttons of the list, by their place in [`shown`]: a press starts recording, one on the
/// button after it sets it back.
const RECORD_KEY: &str = "settings/keybinds-record";
const RESET_KEY: &str = "settings/keybinds-reset-one";

/// A shortcut of the page: its command, the key of its field and what it is called.
struct Shown {
    command: Command,
    key: &'static str,
    title: Message,
}

const fn recordable(command: Command, key: &'static str, title: Message) -> Shown {
    Shown { command, key, title }
}

/// A group of shortcuts: the key of its card, its title and its rows.
type Group = (&'static str, Message, &'static [Shown]);

static GROUPS: [Group; 3] = [
    (
        "settings/keybinds-chats",
        Message::SettingsKeybindsChats,
        &[
            recordable(Command::SessionNew, "settings/keybind-session-new", Message::ConversationNew),
            recordable(Command::ChatSearch, "settings/keybind-search", Message::PaletteTitle),
            recordable(Command::ConversationStop, "settings/keybind-stop", Message::ConversationStop),
        ],
    ),
    (
        "settings/keybinds-window",
        Message::SettingsKeybindsWindow,
        &[
            recordable(Command::WorkspaceChoose, "settings/keybind-workspace", Message::PaletteOpenProject),
            recordable(Command::SurfaceSettings, "settings/keybind-settings-open", Message::PaletteOpenSettings),
            recordable(Command::SidebarToggle, "settings/keybind-sidebar-toggle", Message::CommandSidebarToggle),
            recordable(Command::RailToggle, "settings/keybind-rail-toggle", Message::CommandRailToggle),
        ],
    ),
    (
        "settings/keybinds-navigation",
        Message::SettingsKeybindsNavigation,
        &[
            recordable(Command::SurfaceConversation, "settings/keybind-mode-chat", Message::PaletteToChat),
            recordable(Command::SurfaceCustomization, "settings/keybind-mode-extensions", Message::PaletteToExtensions),
            recordable(Command::SurfaceAutomations, "settings/keybind-mode-automations", Message::PaletteToAutomations),
        ],
    ),
];

/// Every shortcut of the page, in its order.
fn shown() -> impl Iterator<Item = &'static Shown> {
    GROUPS.iter().flat_map(|(_, _, rows)| rows.iter())
}

/// A shortcut that is being recorded, or was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutRecording {
    pub command: Command,
    /// It hears the keys. Afterwards only what stood in its way is left.
    pub is_listening: bool,
    /// The modifiers that are held.
    pub held: Option<String>,
    pub problem: Option<ShortcutProblem>,
}

/// Why the keys that were pressed became no shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutProblem {
    /// They are the shortcut of this command.
    Taken(Command),
    /// The key can be part of none.
    Unusable,
}

/// Key of the field the shortcut of `command` is recorded in, when the page has it.
pub fn shortcut_field_key(command: Command) -> Option<&'static str> {
    shown().find(|row| row.command == command).map(|row| row.key)
}

/// The other command of the page whose shortcut is `combo`.
pub fn shortcut_taken_by(shortcuts: &ShortcutReport, command: Command, combo: &str) -> Option<Command> {
    let others = shown().map(|row| row.command).filter(|other| *other != command);
    others.into_iter().find(|other| {
        let its = shortcuts.row(*other).and_then(|row| row.combo.as_deref());
        its.is_some_and(|its| same_chord(its, combo, KeyPlatform::current()))
    })
}

/// The commands 「全部恢复默认」 sets back.
pub(crate) fn listed_commands() -> impl Iterator<Item = Command> {
    shown().map(|row| row.command)
}

/// What the search finds this page by. The commands have entries of their own there, so these say that they lead
/// to the shortcut.
pub(super) fn contents() -> Vec<Message> {
    vec![
        Message::SettingsKeybindSessionNew,
        Message::SettingsKeybindSearch,
        Message::SettingsKeybindStop,
        Message::SettingsKeybindProject,
        Message::SettingsKeybindSettings,
        Message::SettingsKeybindRail,
    ]
}

/// The controls whose rows say how their last change went.
pub(super) fn saving_rows() -> impl Iterator<Item = &'static str> {
    shown().map(|row| row.key)
}

pub(super) fn head(props: &ViewProps) -> Vec<Node> {
    if props.settings.is_none() {
        return Vec::new();
    }
    let reset = Button::ghost("settings/keybinds-reset", Message::SettingsKeybindsReset).sm().icon(IconName::Undo);
    nodes![reset.press(KEYBINDS_RESET)]
}

fn title_of(command: Command) -> Message {
    shown().find(|row| row.command == command).map_or(command.label(), |row| row.title)
}

/// What the field says of the keys that were pressed last.
fn note(props: &ViewProps, recording: &ShortcutRecording) -> Option<ChoiceLabel> {
    let taken = |words, command| {
        let catalog = I18nCatalog::new(props.language);
        ChoiceLabel::Text(catalog.filled(words, catalog.text(title_of(command))))
    };
    Some(match recording.problem? {
        ShortcutProblem::Taken(command) if recording.is_listening => taken(Message::SettingsKeybindTaken, command),
        ShortcutProblem::Taken(command) => taken(Message::SettingsKeybindNotChanged, command),
        ShortcutProblem::Unusable => Message::SettingsKeybindUnusable.into(),
    })
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    if props.settings.is_none() {
        return Vec::new();
    }
    let mut index = 0..;
    let mut card = |(key, title, rows): &Group| {
        let rows = rows.iter().zip(&mut index).map(|(row, index)| {
            let now = props.shortcuts.row(row.command);
            let combo = now.and_then(|now| now.combo.clone());
            let press = |listbox| UiIntent::Choose { listbox, index };
            let mut field = ShortcutField::new(row.key, row.title, combo).press(press(RECORD_KEY));
            if let Some(recording) = props.recording.as_ref().filter(|recording| recording.command == row.command) {
                field = field
                    .recording(recording.is_listening)
                    .held(recording.held.clone())
                    .conflict(note(props, recording));
            }
            let mut control = nodes![field];
            if now.is_some_and(|now| now.is_overridden) {
                let reset =
                    IconButton::new(format!("{}:reset", row.key), IconName::Undo, Message::SettingsKeybindReset);
                control.push(reset.sm().press(press(RESET_KEY)).into());
            }
            props.saving(row.key, SettingRow::new(format!("{}:row", row.key), row.title).control(control)).into()
        });
        SettingGroup::new(*key, *title).children(rows.collect()).into()
    };
    GROUPS.iter().map(&mut card).collect()
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    (id == KEYBINDS_RESET && props.settings.is_some()).then_some(FeatureAction::ResetKeybinds)
}

pub(super) fn choose(props: &ViewProps, list: &str, index: usize) -> Option<FeatureAction> {
    props.settings.as_ref()?;
    let command = shown().nth(index)?.command;
    match list {
        RECORD_KEY => Some(FeatureAction::RecordShortcut(command)),
        RESET_KEY => props.shortcuts.row(command)?.is_overridden.then_some(FeatureAction::SetShortcut(command, None)),
        _ => None,
    }
}
