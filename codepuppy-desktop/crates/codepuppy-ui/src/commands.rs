//! Closed command set and keyboard shortcuts (E4). Buttons, menus and shortcuts name the same
//! [`Command`]; its wire id is the `CommandId` pages put in their view trees. Default chords use
//! Rune's portable chord text (`mod` is ⌘ on macOS and Ctrl elsewhere) and user overrides come
//! from `CodePuppySettings.keybinds`, keyed by command id.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::CommandId;
use rune::{Chord, Key, KeyEvent, KeyPlatform, Keybind, Label, MenuItem, Mods, Shortcut, Tx, set_labels};

use crate::i18n::{I18nCatalog, Locale, Message};

/// A command the native desktop can run from a button, menu or shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Command {
    SurfaceConversation,
    SurfaceModels,
    SurfaceSettings,
    ModelPickerToggle,
    ConversationSend,
    ConversationSendQueue,
    ConversationSendSteer,
    ConversationReconcile,
    ThemeToggle,
    SettingsRepair,
    WorkspaceChoose,
    AccountSignIn,
    SurfaceCustomization,
    SurfaceAutomations,
    ChatSearch,
    SidebarToggle,
    RailToggle,
    SurfaceAccount,
    ConversationStop,
    ApprovalAllowOnce,
    ApprovalAllowAlways,
    ApprovalDeny,
    ApprovalDismiss,
    AutomationRunNow,
    CustomizationRefresh,
    AccountSignOut,
    ModelsCustomAdd,
    WindowNew,
    SessionNew,
    GoBack,
    GoForward,
    ZoomReset,
    ZoomIn,
    ZoomOut,
    FullScreen,
    CheckForUpdates,
    ExportLogs,
    Relaunch,
    BackUpChats,
    ExportChats,
    OpenBackups,
    ClearData,
    UninstallHelp,
    Licences,
    About,
}

impl Command {
    /// Every command; earlier entries win when two share a chord.
    pub const ALL: [Command; 45] = [
        Command::SurfaceConversation,
        Command::SurfaceModels,
        Command::SurfaceSettings,
        Command::ModelPickerToggle,
        Command::ConversationSend,
        Command::ConversationSendQueue,
        Command::ConversationSendSteer,
        Command::ConversationReconcile,
        Command::ThemeToggle,
        Command::SettingsRepair,
        Command::WorkspaceChoose,
        Command::AccountSignIn,
        Command::SurfaceCustomization,
        Command::SurfaceAutomations,
        Command::ChatSearch,
        Command::SidebarToggle,
        Command::RailToggle,
        Command::SurfaceAccount,
        Command::ConversationStop,
        Command::ApprovalAllowOnce,
        Command::ApprovalAllowAlways,
        Command::ApprovalDeny,
        Command::ApprovalDismiss,
        Command::AutomationRunNow,
        Command::CustomizationRefresh,
        Command::AccountSignOut,
        Command::ModelsCustomAdd,
        Command::WindowNew,
        Command::SessionNew,
        Command::GoBack,
        Command::GoForward,
        Command::ZoomReset,
        Command::ZoomIn,
        Command::ZoomOut,
        Command::FullScreen,
        Command::CheckForUpdates,
        Command::ExportLogs,
        Command::Relaunch,
        Command::BackUpChats,
        Command::ExportChats,
        Command::OpenBackups,
        Command::ClearData,
        Command::UninstallHelp,
        Command::Licences,
        Command::About,
    ];

    /// Wire id (`CommandId` text) used in view trees and as the `keybinds` settings key.
    pub const fn id_str(self) -> &'static str {
        match self {
            Self::SurfaceConversation => "mode.chat",
            Self::SurfaceModels => "mode.models",
            Self::SurfaceSettings => "settings.open",
            Self::ModelPickerToggle => "models.picker.toggle",
            Self::ConversationSend => "conversation.send",
            Self::ConversationSendQueue => "conversation.send-queue",
            Self::ConversationSendSteer => "conversation.send-steer",
            Self::ConversationReconcile => "conversation.reconcile",
            Self::ThemeToggle => "theme.toggle",
            Self::SettingsRepair => "settings.repair",
            Self::WorkspaceChoose => "workspace.choose",
            Self::AccountSignIn => "account.sign-in",
            Self::SurfaceCustomization => "mode.extensions",
            Self::SurfaceAutomations => "mode.automations",
            Self::ChatSearch => "command.palette",
            Self::SidebarToggle => "sidebar.toggle",
            Self::RailToggle => "rail.toggle",
            Self::SurfaceAccount => "account.open",
            Self::ConversationStop => "conversation.stop",
            Self::ApprovalAllowOnce => "approval.allow-once",
            Self::ApprovalAllowAlways => "approval.allow-always",
            Self::ApprovalDeny => "approval.deny",
            Self::ApprovalDismiss => "approval.dismiss",
            Self::AutomationRunNow => "automation.run-now",
            Self::CustomizationRefresh => "customization.refresh",
            Self::AccountSignOut => "account.sign-out",
            Self::ModelsCustomAdd => "models.custom.add",
            Self::WindowNew => "window.new",
            Self::SessionNew => "session.new",
            Self::GoBack => "common.goBack",
            Self::GoForward => "common.goForward",
            Self::ZoomReset => "view.resetZoom",
            Self::ZoomIn => "view.zoomIn",
            Self::ZoomOut => "view.zoomOut",
            Self::FullScreen => "view.toggleFullscreen",
            Self::CheckForUpdates => "app.checkForUpdates",
            Self::ExportLogs => "logs.export",
            Self::Relaunch => "app.relaunch",
            Self::BackUpChats => "chats.backup",
            Self::ExportChats => "chats.export",
            Self::OpenBackups => "chats.backups.open",
            Self::ClearData => "data.clear",
            Self::UninstallHelp => "help.uninstall",
            Self::Licences => "help.licences",
            Self::About => "app.about",
        }
    }

    /// The command whose wire id is `id`.
    pub fn from_id_str(id: &str) -> Option<Command> {
        Self::ALL.into_iter().find(|command| command.id_str() == id)
    }

    /// The command named by a typed id.
    pub fn from_id(id: &CommandId) -> Option<Command> {
        Self::from_id_str(id.as_str())
    }

    /// Default chord text; empty binds nothing. Repairing settings rewrites the document, so it
    /// is never one keystroke away unless the user binds it. Answering an approval is a button: Escape
    /// already returns focus or collapses the approval bar, and an answer is never one stray keystroke
    /// away.
    pub const fn default_keybind(self) -> &'static str {
        match self {
            Self::SurfaceConversation => "mod+1",
            Self::SurfaceSettings => "mod+comma",
            Self::ModelPickerToggle => "mod+shift+m",
            Self::ConversationSend => "mod+enter",
            Self::ConversationStop => "mod+period",
            // The explicit deliveries and the read-only check are buttons; `mod+enter` follows the
            // user's follow-up preference.
            Self::ConversationSendQueue | Self::ConversationSendSteer | Self::ConversationReconcile => "",
            Self::ThemeToggle => "mod+shift+l",
            Self::SettingsRepair => "",
            Self::WorkspaceChoose => "mod+o",
            Self::SurfaceCustomization => "mod+2",
            Self::SurfaceAutomations => "mod+3",
            Self::ChatSearch => "mod+k",
            Self::SidebarToggle => "mod+b",
            Self::RailToggle => "mod+shift+b",
            Self::WindowNew => "mod+shift+n",
            // The first is the one of the released client; the other is what a user tries first.
            Self::SessionNew => "mod+shift+s, mod+n",
            Self::ZoomReset => "mod+0",
            // The second is the same key without Shift.
            Self::ZoomIn => "mod+plus, mod+=",
            Self::ZoomOut => "mod+minus",
            Self::FullScreen => "ctrl+super+f",
            // The modes have the numbers; the models are a page of the settings.
            Self::SurfaceModels
            | Self::AccountSignIn
            | Self::SurfaceAccount
            | Self::ApprovalAllowOnce
            | Self::ApprovalAllowAlways
            | Self::ApprovalDeny
            | Self::ApprovalDismiss
            | Self::AutomationRunNow
            | Self::CustomizationRefresh
            | Self::AccountSignOut
            | Self::ModelsCustomAdd
            | Self::GoBack
            | Self::GoForward
            | Self::CheckForUpdates
            | Self::ExportLogs
            | Self::Relaunch
            | Self::BackUpChats
            | Self::ExportChats
            | Self::OpenBackups
            | Self::ClearData
            | Self::UninstallHelp
            | Self::Licences
            | Self::About => "",
        }
    }

    /// The message that names this command in menus, tooltips and the shortcut list.
    pub const fn label(self) -> Message {
        match self {
            Self::SurfaceConversation => Message::NavConversation,
            Self::SurfaceModels => Message::NavModels,
            Self::SurfaceSettings => Message::NavSettings,
            Self::ModelPickerToggle => Message::ModelsPickerOpen,
            Self::ConversationSend => Message::ConversationSend,
            Self::ConversationSendQueue => Message::ConversationSendQueue,
            Self::ConversationSendSteer => Message::ConversationSendSteer,
            Self::ConversationReconcile => Message::ConversationReconcileNow,
            Self::ThemeToggle => Message::CommandThemeToggle,
            Self::SettingsRepair => Message::SettingsRepair,
            Self::WorkspaceChoose => Message::WorkspaceChoose,
            Self::AccountSignIn => Message::AccountSignIn,
            Self::SurfaceCustomization => Message::NavCustomization,
            Self::SurfaceAutomations => Message::NavAutomations,
            Self::ChatSearch => Message::PaletteTitle,
            Self::SidebarToggle => Message::CommandSidebarToggle,
            Self::RailToggle => Message::CommandRailToggle,
            Self::SurfaceAccount => Message::NavAccount,
            Self::ConversationStop => Message::ConversationStop,
            Self::ApprovalAllowOnce => Message::ApprovalAllowOnce,
            Self::ApprovalAllowAlways => Message::ApprovalAllowAlways,
            Self::ApprovalDeny => Message::ApprovalDeny,
            Self::ApprovalDismiss => Message::ApprovalDismiss,
            Self::AutomationRunNow => Message::AutomationRunNow,
            Self::CustomizationRefresh => Message::CustomizationRefresh,
            Self::AccountSignOut => Message::AccountSignOut,
            Self::ModelsCustomAdd => Message::ModelsCustomAdd,
            Self::WindowNew => Message::CommandWindowNew,
            Self::SessionNew => Message::ConversationNew,
            Self::GoBack => Message::CommandGoBack,
            Self::GoForward => Message::CommandGoForward,
            Self::ZoomReset => Message::CommandZoomReset,
            Self::ZoomIn => Message::CommandZoomIn,
            Self::ZoomOut => Message::CommandZoomOut,
            Self::FullScreen => Message::CommandFullScreen,
            Self::CheckForUpdates => Message::CommandCheckForUpdates,
            Self::ExportLogs => Message::CommandExportLogs,
            Self::Relaunch => Message::CommandRelaunch,
            Self::BackUpChats => Message::CommandChatsBackUp,
            Self::ExportChats => Message::CommandChatsExport,
            Self::OpenBackups => Message::CommandBackupsOpen,
            Self::ClearData => Message::CommandDataClear,
            Self::UninstallHelp => Message::CommandUninstallHelp,
            Self::Licences => Message::CommandLicences,
            Self::About => Message::MenuAbout,
        }
    }
}

/// One command's effective shortcut as the shortcut list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutRow {
    pub command: Command,
    /// The chord the list shows, as it is written to the settings; `None` when nothing is bound. A command may
    /// have more than this first one.
    pub combo: Option<String>,
    /// The user's `keybinds` names this command (a valid override or an unparsable one).
    pub is_overridden: bool,
}

/// The shortcut list of one platform: every command with the chord it has now. The composition root builds it
/// for the platform it runs on; pages only show it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShortcutReport {
    pub rows: Vec<ShortcutRow>,
}

impl ShortcutReport {
    /// The report for `keybinds` (command id → chord text) on `platform`.
    pub fn new(keybinds: &BTreeMap<String, String>, platform: KeyPlatform) -> ShortcutReport {
        let registry = CommandRegistry::from_overrides(keybinds);
        let row = |command: Command| ShortcutRow {
            command,
            combo: registry.keybind(command).chords_on(platform).first().map(Chord::to_string),
            is_overridden: keybinds.get(command.id_str()).is_some_and(|spec| !spec.trim().is_empty()),
        };
        ShortcutReport { rows: Command::ALL.into_iter().map(row).collect() }
    }

    /// The row of `command`.
    pub fn row(&self, command: Command) -> Option<&ShortcutRow> {
        self.rows.iter().find(|row| row.command == command)
    }
}

/// Effective shortcuts: defaults merged with the user's overrides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandRegistry {
    bindings: Vec<(Command, Keybind)>,
}

impl Default for CommandRegistry {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl CommandRegistry {
    /// The default shortcuts.
    pub fn with_defaults() -> Self {
        Self::from_overrides(&BTreeMap::new())
    }

    /// Defaults merged with `keybinds` (command id → chord text). A non-blank override replaces
    /// the default (`none` unbinds the command), and a chord of it that is a default of another command
    /// is no longer that one's; blank entries and ids of other surfaces are ignored; an override that does
    /// not parse keeps the default.
    pub fn from_overrides(keybinds: &BTreeMap<String, String>) -> Self {
        let chosen: BTreeMap<Command, Keybind> = Command::ALL
            .into_iter()
            .filter_map(|command| {
                let spec = keybinds.get(command.id_str()).map(|spec| spec.trim()).filter(|spec| !spec.is_empty())?;
                Some((command, spec.parse().ok()?))
            })
            .collect();
        let is_taken = |chord: &Chord| {
            let mut taken = chosen.values().flat_map(Keybind::chords);
            taken.any(|taken| taken.same_keys(chord, KeyPlatform::current()))
        };
        let default = |command: Command| {
            let mut chords = command.default_keybind().parse::<Keybind>().unwrap_or_default().chords().to_vec();
            chords.retain(|chord| !is_taken(chord));
            Keybind::from(&chords[..])
        };
        let binding = |command| (command, chosen.get(&command).cloned().unwrap_or_else(|| default(command)));
        Self { bindings: Command::ALL.into_iter().map(binding).collect() }
    }

    /// The effective keybind of `command` (empty when unbound).
    pub fn keybind(&self, command: Command) -> Keybind {
        self.bindings
            .iter()
            .find(|(bound, _)| *bound == command)
            .map(|(_, keybind)| keybind.clone())
            .unwrap_or_default()
    }

    /// Canonical chord text of `command` on `platform` (as written to settings), empty when unbound.
    pub fn spec(&self, command: Command, platform: KeyPlatform) -> String {
        self.keybind(command).spec_on(platform)
    }

    /// Platform-styled chord label (`⌘,` on macOS, `Ctrl+,` elsewhere), empty when unbound.
    pub fn shortcut_label(&self, command: Command, platform: KeyPlatform) -> String {
        self.keybind(command).label_on(platform)
    }

    /// The command a key press runs on `platform`, if any.
    pub fn lookup(&self, event: &KeyEvent, platform: KeyPlatform) -> Option<Command> {
        self.bindings.iter().find(|(_, keybind)| keybind.matches_on(event, platform)).map(|(command, _)| *command)
    }
}

/// The chord `event` is, as it is written to the settings: what a shortcut that is being recorded becomes. The
/// key is the character it typed, or, when that is none of ASCII (Option on a Mac, a layout of another script),
/// the one it types without modifiers, `base`, and after that the one in its `place` on a US keyboard. `None`
/// for a key no shortcut can have: a lock, a dead key, one of an input method.
pub fn recorded_chord(event: &KeyEvent, base: Option<char>, place: Option<char>) -> Option<String> {
    let of_char = |letter: char| match letter {
        ' ' => Some(String::from("space")),
        ',' => Some(String::from("comma")),
        '+' => Some(String::from("plus")),
        letter => letter.is_ascii_graphic().then(|| letter.to_string()),
    };
    let key = match &event.key {
        Key::Command(letter) => of_char(*letter).or_else(|| base.or(place).and_then(of_char))?,
        Key::Text(typed) => {
            let mut letters = typed.chars();
            let typed = letters.next().filter(|_| letters.next().is_none()).and_then(of_char);
            typed.or_else(|| base.and_then(of_char)).or_else(|| place.and_then(of_char))?
        }
        Key::Function(number) => format!("f{number}"),
        Key::Enter => String::from("enter"),
        Key::Tab => String::from("tab"),
        Key::Backspace => String::from("backspace"),
        Key::Delete => String::from("delete"),
        Key::Insert => String::from("insert"),
        Key::Left => String::from("left"),
        Key::Right => String::from("right"),
        Key::Up => String::from("up"),
        Key::Down => String::from("down"),
        Key::Home => String::from("home"),
        Key::End => String::from("end"),
        Key::PageUp => String::from("pageup"),
        Key::PageDown => String::from("pagedown"),
        _ => return None,
    };
    let held = held_modifiers(event.mods).map(|held| held + "+").unwrap_or_default();
    Chord::parse(&(held + &key)).ok().map(|chord| chord.to_string())
}

/// The character a US keyboard has where the key of a handler sits, for [`recorded_chord`].
pub fn key_in_place(tx: &Tx) -> Option<char> {
    let key = Shortcut::from_physical_key(tx.physical_key()?, Mods::NONE).ok()?.to_string();
    let mut letters = key.chars();
    match (letters.next(), letters.next(), key.as_str()) {
        (letter, None, _) => letter,
        (_, _, "minus") => Some('-'),
        (_, _, "equal") => Some('='),
        (_, _, "comma") => Some(','),
        (_, _, "period") => Some('.'),
        (_, _, "slash") => Some('/'),
        (_, _, "semicolon") => Some(';'),
        (_, _, "quote") => Some('\''),
        (_, _, "bracketleft") => Some('['),
        (_, _, "bracketright") => Some(']'),
        (_, _, "backslash") => Some('\\'),
        (_, _, "backquote") => Some('`'),
        _ => None,
    }
}

/// Whether a press of `one` is one of `other` as well.
pub fn same_chord(one: &str, other: &str, platform: KeyPlatform) -> bool {
    let (one, other) = (Chord::parse(one), Chord::parse(other));
    one.is_ok_and(|one| other.is_ok_and(|other| one.same_keys(&other, platform)))
}

/// The modifiers that are held, as a chord is written; `None` for none.
pub fn held_modifiers(mods: Mods) -> Option<String> {
    let is_mac = KeyPlatform::current() == KeyPlatform::Mac;
    let held = [
        (mods.cmd, "mod"),
        (mods.ctrl && (is_mac || !mods.cmd), "ctrl"),
        (mods.alt, "alt"),
        (mods.shift, "shift"),
        (mods.logo && !is_mac, "super"),
    ];
    let held: Vec<&str> = held.into_iter().filter_map(|(is_held, name)| is_held.then_some(name)).collect();
    (!held.is_empty()).then(|| held.join("+"))
}

/// What a chord asks of the text field that has the focus. The chords are those of the platform and
/// are not the user's to bind; Rune itself reads the clipboard for the paste chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditChord {
    SelectAll,
    Undo,
}

impl EditChord {
    /// The edit `event` asks for on `platform`, if any.
    pub fn of(event: &KeyEvent, platform: KeyPlatform) -> Option<EditChord> {
        match event.edit_command_on(platform)? {
            'a' => Some(Self::SelectAll),
            'z' if !event.mods.shift => Some(Self::Undo),
            _ => None,
        }
    }
}

/// A menu of the native menu bar (E4). Its entries can only be closed [`Command`]s, so the menu does
/// nothing a button or a shortcut could not. The Edit and Window menus of macOS are Rune's own
/// (`App::standard_menus`): undo, cut and paste belong to the field that has focus, not to the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DesktopMenu {
    /// The menu named after the application. Only macOS has one.
    Application,
    File,
    View,
    /// What this computer keeps of the chats.
    Data,
    /// macOS has the rest of what is in it in the menu of the application.
    Help,
}

impl DesktopMenu {
    pub const ALL: [DesktopMenu; 5] = [Self::Application, Self::File, Self::View, Self::Data, Self::Help];

    /// What the menu offers on `platform`, in order. macOS keeps the settings in the application
    /// menu, the others list them with the pages.
    pub const fn commands(self, platform: KeyPlatform) -> &'static [Command] {
        match (self, platform) {
            (Self::Application, KeyPlatform::Mac) => {
                &[Command::CheckForUpdates, Command::SurfaceSettings, Command::Relaunch, Command::ExportLogs]
            }
            (Self::Application, KeyPlatform::Windows | KeyPlatform::Linux) => &[],
            (Self::Help, KeyPlatform::Mac) => &[Command::Licences],
            (Self::Help, KeyPlatform::Windows | KeyPlatform::Linux) => {
                &[Command::CheckForUpdates, Command::ExportLogs, Command::About, Command::Licences]
            }
            (Self::Data, _) => &[
                Command::BackUpChats,
                Command::ExportChats,
                Command::OpenBackups,
                Command::ClearData,
                Command::UninstallHelp,
            ],
            (Self::File, _) => &[Command::SessionNew, Command::WorkspaceChoose, Command::WindowNew],
            (Self::View, KeyPlatform::Mac) => &[
                Command::SurfaceConversation,
                Command::SurfaceModels,
                Command::SurfaceCustomization,
                Command::SurfaceAutomations,
                Command::SurfaceAccount,
                Command::SidebarToggle,
                Command::RailToggle,
                Command::ThemeToggle,
                Command::ZoomReset,
                Command::ZoomIn,
                Command::ZoomOut,
                Command::FullScreen,
            ],
            (Self::View, KeyPlatform::Windows | KeyPlatform::Linux) => &[
                Command::SurfaceConversation,
                Command::SurfaceModels,
                Command::SurfaceCustomization,
                Command::SurfaceAutomations,
                Command::SurfaceAccount,
                Command::SidebarToggle,
                Command::RailToggle,
                Command::SurfaceSettings,
                Command::ThemeToggle,
                Command::ZoomReset,
                Command::ZoomIn,
                Command::ZoomOut,
                Command::FullScreen,
            ],
        }
    }

    /// The name entries are placed under. It is the same in every language; [`name_menus`] says how it
    /// reads. The application menu has none.
    const fn name(self) -> Option<&'static str> {
        match self {
            Self::Application => None,
            Self::File => Some("File"),
            Self::View => Some("View"),
            Self::Data => Some("Data"),
            Self::Help => Some("Help"),
        }
    }

    /// Every entry of the menu bar on `platform`, in the language of `catalog` and with the chords
    /// `registry` has in effect. An entry hands its command to `run`, and `about` shows what this application
    /// is. The window sees a chord before the menu does, so one press runs one command, and the menu runs it
    /// when no window is there.
    pub fn items<S: 'static>(
        registry: &CommandRegistry,
        platform: KeyPlatform,
        catalog: &I18nCatalog,
        run: fn(&mut S, Command, &mut Tx),
        about: fn(&mut S, &mut Tx),
    ) -> Vec<MenuItem<S>> {
        let mut items = Vec::new();
        if platform == KeyPlatform::Mac {
            items.push(MenuItem::about(catalog.text(Message::MenuAbout), about).id("app.about"));
        }
        for menu in Self::ALL {
            let place = |item: MenuItem<S>| match menu.name() {
                Some(name) => item.menu(name),
                None => item,
            };
            for command in menu.commands(platform) {
                let begins_a_group = matches!(
                    command,
                    Command::ThemeToggle
                        | Command::ZoomReset
                        | Command::FullScreen
                        | Command::OpenBackups
                        | Command::ClearData
                );
                if begins_a_group {
                    items.push(place(MenuItem::separator()));
                }
                let entry = MenuItem::with_action(catalog.text(command.label()), move |state, tx| {
                    run(state, *command, tx);
                });
                let entry = place(entry.id(command.id_str()).keys_first());
                // A menu shows one chord; every chord of the command still runs it in a window.
                let spec = registry.spec(*command, platform);
                let chord = spec.split(", ").next().and_then(|chord| Shortcut::parse_on(chord, platform).ok());
                items.push(match chord {
                    Some(chord) => entry.key_equivalent(chord),
                    None => entry,
                });
            }
        }
        items
    }
}

/// How `label` reads in the menus, for what the desktop names itself.
const fn menu_label(label: Label<'_>) -> Option<Message> {
    match label {
        Label::Undo => Some(Message::EditUndo),
        Label::Redo => Some(Message::EditRedo),
        Label::Cut => Some(Message::EditCut),
        Label::Copy => Some(Message::EditCopy),
        Label::Paste => Some(Message::EditPaste),
        Label::SelectAll => Some(Message::EditSelectAll),
        Label::OpenLink => Some(Message::LinkOpen),
        Label::CopyLink => Some(Message::LinkCopy),
        Label::Minimize => Some(Message::WindowMinimize),
        Label::Zoom => Some(Message::WindowMaximize),
        Label::BringAllToFront => Some(Message::WindowAllToFront),
        Label::Close => Some(Message::WindowClose),
        Label::About(_) => Some(Message::MenuAbout),
        Label::Services => Some(Message::MenuServices),
        Label::Hide(_) => Some(Message::MenuHide),
        Label::HideOthers => Some(Message::MenuHideOthers),
        Label::ShowAll => Some(Message::MenuShowAll),
        Label::Quit(_) => Some(Message::MenuQuit),
        Label::Menu(name) => match name.as_bytes() {
            b"File" => Some(Message::MenuFile),
            b"Edit" => Some(Message::MenuEdit),
            b"View" => Some(Message::MenuView),
            b"Data" => Some(Message::MenuData),
            b"Window" => Some(Message::MenuWindow),
            b"Help" => Some(Message::MenuHelp),
            _ => None,
        },
        _ => None,
    }
}

/// Names the menus of this process, and the standard entries Rune puts in them, in `locale`.
pub fn name_menus(locale: Locale) {
    let catalog = I18nCatalog::new(locale);
    set_labels(move |label| menu_label(label).map(|message| catalog.text(message).to_owned()));
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use rune::MenuLocation;

    use super::*;

    fn press(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
    }

    #[test]
    fn the_edit_chords_are_the_ones_of_each_platform() {
        let of = |key: Key, mods, platform| EditChord::of(&press(key, mods), platform);
        for platform in [KeyPlatform::Mac, KeyPlatform::Windows, KeyPlatform::Linux] {
            assert_eq!(of(Key::Command('a'), Mods::CMD, platform), Some(EditChord::SelectAll), "{platform:?}");
            assert_eq!(of(Key::Command('z'), Mods::CMD, platform), Some(EditChord::Undo), "{platform:?}");
            // Redo, paste and plain typing are none of them.
            assert_eq!(of(Key::Command('z'), Mods { shift: true, ..Mods::CMD }, platform), None, "{platform:?}");
            assert_eq!(of(Key::Command('v'), Mods::CMD, platform), None, "{platform:?}");
            assert_eq!(of(Key::Text(String::from("a")), Mods::NONE, platform), None, "{platform:?}");
        }
    }

    #[test]
    fn every_command_has_a_valid_unique_id_and_parsing_default() {
        for command in Command::ALL {
            assert!(CommandId::new(command.id_str()).is_ok());
            assert_eq!(Command::from_id_str(command.id_str()), Some(command));
            let parsed = command.default_keybind().parse::<Keybind>();
            assert!(parsed.is_ok(), "{command:?}");
        }
        assert_eq!(
            Command::from_id(&CommandId::new("models.picker.toggle").unwrap()),
            Some(Command::ModelPickerToggle)
        );
        assert_eq!(Command::from_id_str("session.none"), None);
    }

    #[test]
    fn every_command_has_a_unique_id_and_default_chords_clash_with_nothing() {
        let mut ids = std::collections::BTreeSet::new();
        for command in Command::ALL {
            assert!(ids.insert(command.id_str()), "{command:?} reuses an id");
        }
        assert_eq!(ids.len(), Command::ALL.len());
        for (id, command) in [
            ("mode.extensions", Command::SurfaceCustomization),
            ("account.open", Command::SurfaceAccount),
            ("session.new", Command::SessionNew),
            ("conversation.stop", Command::ConversationStop),
            ("approval.allow-once", Command::ApprovalAllowOnce),
            ("account.sign-out", Command::AccountSignOut),
        ] {
            assert_eq!(Command::from_id_str(id), Some(command));
        }
        let chords: Vec<(Command, Keybind)> = Command::ALL
            .iter()
            .map(|command| (*command, command.default_keybind().parse::<Keybind>().unwrap()))
            .collect();
        for platform in [KeyPlatform::Mac, KeyPlatform::Windows, KeyPlatform::Linux] {
            for (index, (first, a)) in chords.iter().enumerate() {
                for (second, b) in chords.iter().skip(index + 1) {
                    let clash = a
                        .chords_on(platform)
                        .iter()
                        .any(|chord| b.chords_on(platform).iter().any(|other| chord.same_keys(other, platform)));
                    assert!(!clash, "{first:?} and {second:?} share a chord on {platform:?}");
                }
            }
        }
        // The surface chords are real chords that the registry runs.
        let runs = |key, mods| CommandRegistry::default().lookup(&press(Key::Command(key), mods), KeyPlatform::Mac);
        assert_eq!(runs('2', Mods::CMD), Some(Command::SurfaceCustomization));
        assert_eq!(runs('3', Mods::CMD), Some(Command::SurfaceAutomations));
        assert_eq!(runs('k', Mods::CMD), Some(Command::ChatSearch));
        assert_eq!(runs('b', Mods::CMD), Some(Command::SidebarToggle));
        assert_eq!(runs('b', Mods::CMD.union(Mods::SHIFT)), Some(Command::RailToggle));
        assert_eq!(['4', '5'].map(|number| runs(number, Mods::CMD)), [None, None], "there are three modes");
        // Answers and sign-out stay buttons.
        for command in [Command::ApprovalAllowAlways, Command::AccountSignOut] {
            assert_eq!(command.default_keybind(), "", "{command:?}");
        }
        let period = press(Key::Command('.'), Mods::CMD);
        assert_eq!(CommandRegistry::default().lookup(&period, KeyPlatform::Mac), Some(Command::ConversationStop));
    }

    #[test]
    fn shortcut_report_lists_every_command_with_the_chord_it_has() {
        let combo = |report: &ShortcutReport, command| report.row(command).unwrap().combo.clone();
        let is_overridden = |report: &ShortcutReport| -> Vec<Command> {
            report.rows.iter().filter(|row| row.is_overridden).map(|row| row.command).collect()
        };
        let report = ShortcutReport::new(&BTreeMap::new(), KeyPlatform::Mac);
        assert_eq!(report.rows.len(), Command::ALL.len());
        assert_eq!(is_overridden(&report), []);
        assert_eq!(combo(&report, Command::SurfaceSettings).as_deref(), Some("mod+comma"));
        assert_eq!(combo(&report, Command::SessionNew).as_deref(), Some("mod+shift+s"), "the first of the two");
        assert_eq!(combo(&report, Command::SettingsRepair), None, "repair is unbound by default");
        let keybinds = BTreeMap::from([
            (String::from("account.sign-in"), String::from("mod+shift+p")),
            (String::from("theme.toggle"), String::from("mod+shift+")),
            (String::from("mode.models"), String::from("  ")),
            (String::from("session.new"), String::from("mod+n")),
            (String::from("rail.toggle"), String::from("none")),
        ]);
        let report = ShortcutReport::new(&keybinds, KeyPlatform::Windows);
        let overridden = [Command::ThemeToggle, Command::AccountSignIn, Command::RailToggle, Command::SessionNew];
        assert_eq!(is_overridden(&report), overridden);
        assert_eq!(combo(&report, Command::AccountSignIn).as_deref(), Some("mod+shift+p"));
        assert_eq!(combo(&report, Command::ThemeToggle).as_deref(), Some("mod+shift+l"), "nobody can press the other");
        assert_eq!(combo(&report, Command::RailToggle), None);
    }

    /// The chord a user set is that of the command they set it for, though another one has it by default.
    #[test]
    fn a_chord_the_user_set_leaves_the_command_that_has_it_by_default() {
        let keybinds = BTreeMap::from([(String::from("workspace.choose"), String::from("mod+n"))]);
        let registry = CommandRegistry::from_overrides(&keybinds);
        let runs = |key, mods| registry.lookup(&press(Key::Command(key), mods), KeyPlatform::current());
        assert_eq!(runs('n', Mods::CMD), Some(Command::WorkspaceChoose));
        assert_eq!(
            runs('s', Mods::CMD.union(Mods::SHIFT)),
            Some(Command::SessionNew),
            "its other chord is still its own"
        );
        assert_eq!(runs('o', Mods::CMD), None);
        assert_eq!(registry.spec(Command::SessionNew, KeyPlatform::current()), "mod+shift+s");
    }

    #[test]
    fn a_recorded_key_press_is_written_as_the_chord_it_is() {
        let of = |key, mods| recorded_chord(&press(key, mods), None, None);
        let typed = |text: &str| Key::Text(text.to_owned());
        let both = Mods::CMD.union(Mods::SHIFT);
        for (chord, key, mods) in [
            ("mod+shift+s", Key::Command('s'), both),
            ("mod+comma", Key::Command(','), Mods::CMD),
            ("mod+plus", Key::Command('+'), Mods::CMD),
            ("mod+space", typed(" "), Mods::CMD),
            ("shift+k", typed("K"), Mods::SHIFT),
            ("f5", Key::Function(5), Mods::NONE),
            ("mod+left", Key::Left, Mods::CMD),
        ] {
            let recorded = of(key.clone(), mods).unwrap();
            assert_eq!(recorded, chord);
            let platform = KeyPlatform::current();
            assert!(recorded.parse::<Keybind>().unwrap().matches_on(&press(key, mods), platform), "{chord} runs");
        }
        // Option types another character, and a Cyrillic key none of ASCII: the key is meant.
        let alt = Mods { alt: true, ..Mods::NONE };
        assert_eq!(recorded_chord(&press(typed("å"), alt), Some('a'), None).as_deref(), Some("alt+a"));
        assert_eq!(recorded_chord(&press(typed("ф"), alt), Some('ф'), Some('a')).as_deref(), Some("alt+a"));
        assert_eq!(of(typed("ф"), alt), None);
        assert_eq!(of(typed("你好"), Mods::NONE), None);
        assert_eq!(of(Key::CapsLock, Mods::NONE), None);
        assert_eq!(held_modifiers(both).as_deref(), Some("mod+shift"));
        assert_eq!(held_modifiers(Mods::NONE), None);
        assert!(same_chord("mod+shift+s", "shift+cmd+s", KeyPlatform::Mac));
        assert!(!same_chord("mod+s", "mod+shift+s", KeyPlatform::Mac));
        assert!(!same_chord("", "mod+s", KeyPlatform::Mac));
    }

    #[test]
    fn default_shortcuts_resolve_per_platform() {
        let registry = CommandRegistry::default();
        // Bare `cmd` is the platform's primary modifier on every build host.
        let mac_settings = press(Key::Command(','), Mods::CMD);
        assert_eq!(registry.lookup(&mac_settings, KeyPlatform::Mac), Some(Command::SurfaceSettings));
        let win_extensions = press(Key::Command('2'), Mods::CMD);
        assert_eq!(registry.lookup(&win_extensions, KeyPlatform::Windows), Some(Command::SurfaceCustomization));
        let send = press(Key::Enter, Mods::CMD);
        assert_eq!(registry.lookup(&send, KeyPlatform::Linux), Some(Command::ConversationSend));
        let plain_enter = press(Key::Enter, Mods::NONE);
        assert_eq!(registry.lookup(&plain_enter, KeyPlatform::Mac), None);
        let theme = press(Key::Command('l'), Mods::CMD.union(Mods::SHIFT));
        assert_eq!(registry.lookup(&theme, KeyPlatform::Mac), Some(Command::ThemeToggle));
        // Both ways to a new chat, and the window more that is one key further.
        for (key, mods, command) in [
            ('n', Mods::CMD, Command::SessionNew),
            ('s', Mods::CMD.union(Mods::SHIFT), Command::SessionNew),
            ('n', Mods::CMD.union(Mods::SHIFT), Command::WindowNew),
        ] {
            assert_eq!(registry.lookup(&press(Key::Command(key), mods), KeyPlatform::Mac), Some(command));
        }
        assert_eq!(registry.spec(Command::SurfaceSettings, KeyPlatform::Mac), "mod+comma");
        assert_eq!(registry.shortcut_label(Command::SettingsRepair, KeyPlatform::Mac), "");
        assert!(!registry.shortcut_label(Command::SurfaceSettings, KeyPlatform::Windows).is_empty());
    }

    #[test]
    fn user_overrides_replace_unbind_or_fall_back() {
        let keybinds = BTreeMap::from([
            (String::from("settings.repair"), String::from("mod+shift+r")),
            (String::from("theme.toggle"), String::from("none")),
            (String::from("mode.chat"), String::from("mod+shift+")),
            (String::from("mode.extensions"), String::from("   ")),
            (String::from("session.new"), String::from("mod+shift+s")),
        ]);
        let registry = CommandRegistry::from_overrides(&keybinds);
        let repair = press(Key::Command('r'), Mods::CMD.union(Mods::SHIFT));
        assert_eq!(registry.lookup(&repair, KeyPlatform::Mac), Some(Command::SettingsRepair));
        let theme = press(Key::Command('l'), Mods::CMD.union(Mods::SHIFT));
        assert_eq!(registry.lookup(&theme, KeyPlatform::Mac), None);
        assert_eq!(registry.spec(Command::SurfaceCustomization, KeyPlatform::Mac), "mod+2");
        assert_eq!(registry.spec(Command::SurfaceConversation, KeyPlatform::Mac), "mod+1");
        // Of two that were given one chord the first in the list runs.
        let clash = ["account.sign-in", "mode.models"].map(|id| (id.to_owned(), String::from("mod+shift+1")));
        let registry = CommandRegistry::from_overrides(&BTreeMap::from(clash));
        let one = press(Key::Command('1'), Mods::CMD.union(Mods::SHIFT));
        assert_eq!(registry.lookup(&one, KeyPlatform::Mac), Some(Command::SurfaceModels));
    }

    /// What the menu ran, in the order it ran it, and `None` for the about panel.
    type Ran = Vec<Option<Command>>;

    fn menu(registry: &CommandRegistry, platform: KeyPlatform, locale: Locale) -> Vec<MenuItem<Ran>> {
        let catalog = I18nCatalog::new(locale);
        DesktopMenu::items(
            registry,
            platform,
            &catalog,
            |ran, command, _| ran.push(Some(command)),
            |ran, _| ran.push(None),
        )
    }

    #[test]
    fn every_menu_entry_runs_the_one_command_it_is_named_after() {
        for platform in [KeyPlatform::Mac, KeyPlatform::Windows, KeyPlatform::Linux] {
            let items = menu(&CommandRegistry::default(), platform, Locale::ZhCn);
            let mut offered = Vec::new();
            let (about, entries): (Vec<_>, Vec<_>) =
                items.iter().filter(|item| !item.is_separator()).partition(|item| item.is_about());
            assert_eq!(about.len(), usize::from(platform == KeyPlatform::Mac), "only macOS has a menu for it");
            for item in about {
                let mut ran = Ran::new();
                assert!(item.invoke(&mut ran, &mut Tx::default()));
                assert_eq!((item.title(), ran), ("关于 Code Puppy", vec![None]));
            }
            for item in entries {
                let command = Command::from_id_str(item.item_id()).expect("an entry that is no command");
                assert_eq!(item.title(), I18nCatalog::new(Locale::ZhCn).text(command.label()));
                let mut ran = Ran::new();
                assert!(item.invoke(&mut ran, &mut Tx::default()), "{command:?}");
                assert_eq!(ran, [Some(command)], "{platform:?}");
                offered.push(command);
            }
            let unique: std::collections::BTreeSet<Command> = offered.iter().copied().collect();
            assert_eq!(unique.len(), offered.len(), "{platform:?} offers a command twice");
            for command in [
                Command::SessionNew,
                Command::WindowNew,
                Command::WorkspaceChoose,
                Command::SurfaceSettings,
                Command::ThemeToggle,
                Command::ZoomReset,
                Command::ZoomIn,
                Command::ZoomOut,
                Command::FullScreen,
                Command::ExportLogs,
                Command::BackUpChats,
                Command::ExportChats,
                Command::OpenBackups,
                Command::ClearData,
                Command::UninstallHelp,
                Command::Licences,
            ] {
                assert!(unique.contains(&command), "{command:?} is missing on {platform:?}");
            }
        }
    }

    #[test]
    fn the_menu_places_its_entries_and_shows_the_chords_in_effect() {
        let find = |items: &[MenuItem<Ran>], command: Command| {
            let item = items.iter().find(|item| item.item_id() == command.id_str()).unwrap();
            (item.location().clone(), item.key_equivalent_shortcut().cloned(), item.is_keys_first())
        };
        let chord = |text: &str, platform| Shortcut::parse_on(text, platform).ok();
        let named = |name: &str| MenuLocation::Named(name.to_owned());

        let mac = menu(&CommandRegistry::default(), KeyPlatform::Mac, Locale::EnUs);
        assert_eq!(
            find(&mac, Command::WindowNew),
            (named("File"), chord("cmd+shift+n", KeyPlatform::Mac), true),
            "the window sees the chord first, so it never runs twice"
        );
        assert_eq!(
            find(&mac, Command::SurfaceSettings),
            (MenuLocation::App, chord("cmd+comma", KeyPlatform::Mac), true)
        );
        assert_eq!(find(&mac, Command::SessionNew), (named("File"), chord("cmd+shift+s", KeyPlatform::Mac), true));
        let windows = menu(&CommandRegistry::default(), KeyPlatform::Windows, Locale::EnUs);
        assert_eq!(
            find(&windows, Command::SurfaceSettings),
            (named("View"), chord("ctrl+comma", KeyPlatform::Windows), true),
            "there is no application menu to put them in"
        );

        let keybinds = BTreeMap::from([
            (String::from("window.new"), String::from("mod+alt+n")),
            (String::from("theme.toggle"), String::from("none")),
        ]);
        let changed = menu(&CommandRegistry::from_overrides(&keybinds), KeyPlatform::Mac, Locale::EnUs);
        assert_eq!(find(&changed, Command::WindowNew).1, chord("cmd+alt+n", KeyPlatform::Mac));
        assert_eq!(find(&changed, Command::ThemeToggle).1, None, "an unbound command shows no chord");
    }

    #[test]
    fn the_menus_and_their_standard_entries_are_named_in_chinese() {
        let zh = I18nCatalog::new(Locale::ZhCn);
        let named = |label| menu_label(label).map(|message| zh.text(message));
        let menus = ["File", "Edit", "View", "Data", "Window", "Help"].map(|name| named(Label::Menu(name)));
        assert_eq!(menus, ["文件", "编辑", "视图", "数据", "窗口", "帮助"].map(Some));
        let edit = [Label::Undo, Label::Redo, Label::Cut, Label::Copy, Label::Paste, Label::SelectAll].map(named);
        assert_eq!(edit, [Some("撤销"), Some("重做"), Some("剪切"), Some("复制"), Some("粘贴"), Some("全选")]);
        assert_eq!([Label::OpenLink, Label::CopyLink].map(named), [Some("打开链接"), Some("复制链接")]);
        let window = [Label::Minimize, Label::Zoom, Label::BringAllToFront, Label::Close].map(named);
        assert_eq!(window, [Some("最小化"), Some("最大化"), Some("前置全部窗口"), Some("关闭窗口")]);
        let app = "Code Puppy";
        let own = [Label::About(app), Label::Services, Label::Hide(app), Label::HideOthers, Label::ShowAll];
        let words = ["关于 Code Puppy", "服务", "隐藏 Code Puppy", "隐藏其他", "全部显示"];
        assert_eq!(own.map(named), words.map(Some));
        assert_eq!(named(Label::Quit(app)), Some("退出 Code Puppy"));
        assert_eq!(named(Label::Menu("History")), None, "a menu that is not ours keeps its name");
        for menu in DesktopMenu::ALL {
            assert!(menu.name().is_none_or(|name| named(Label::Menu(name)).is_some()), "{menu:?} has no name");
        }
    }
}
