//! Closed command set and keyboard shortcuts (E4). Buttons, menus and shortcuts name the same
//! [`Command`]; its wire id is the `CommandId` pages put in their view trees. Default chords use
//! Rune's portable chord text (`mod` is ⌘ on macOS and Ctrl elsewhere) and user overrides come
//! from `CodePuppySettings.keybinds`, keyed by command id.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::CommandId;
use rune::{KeyEvent, KeyPlatform, Keybind};

use crate::i18n::Message;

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
}

impl Command {
    /// Every command; earlier entries win when two share a chord.
    pub const ALL: [Command; 12] = [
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
    /// is never one keystroke away unless the user binds it.
    pub const fn default_keybind(self) -> &'static str {
        match self {
            Self::SurfaceConversation => "mod+1",
            Self::SurfaceModels => "mod+2",
            Self::SurfaceSettings => "mod+comma",
            Self::ModelPickerToggle => "mod+shift+m",
            Self::ConversationSend => "mod+enter",
            // The explicit deliveries and the read-only check are buttons; `mod+enter` follows the
            // user's follow-up preference.
            Self::ConversationSendQueue | Self::ConversationSendSteer | Self::ConversationReconcile => "",
            Self::ThemeToggle => "mod+shift+l",
            Self::SettingsRepair => "",
            Self::WorkspaceChoose => "mod+o",
            Self::AccountSignIn => "",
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
        }
    }
}

/// A command whose id, label and default chord are fixed, but which the desktop shell does not run
/// yet. Pages already name it in their view trees (a press arrives as `UiIntent::Command` with its
/// id). It moves into [`Command`], and its chord into the [`CommandRegistry`], in the same change
/// that gives the shell's exhaustive command dispatch its arm, so nothing is bound that runs
/// nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StagedCommand {
    SurfaceCustomization,
    SurfaceAutomations,
    SurfaceWorkspace,
    SurfaceAccount,
    ConversationStop,
    ApprovalAllowOnce,
    ApprovalAllowAlways,
    ApprovalDeny,
    ApprovalDismiss,
    AutomationRunNow,
    CustomizationRefresh,
    AccountSignOut,
}

impl StagedCommand {
    /// Every staged command.
    pub const ALL: [StagedCommand; 12] = [
        StagedCommand::SurfaceCustomization,
        StagedCommand::SurfaceAutomations,
        StagedCommand::SurfaceWorkspace,
        StagedCommand::SurfaceAccount,
        StagedCommand::ConversationStop,
        StagedCommand::ApprovalAllowOnce,
        StagedCommand::ApprovalAllowAlways,
        StagedCommand::ApprovalDeny,
        StagedCommand::ApprovalDismiss,
        StagedCommand::AutomationRunNow,
        StagedCommand::CustomizationRefresh,
        StagedCommand::AccountSignOut,
    ];

    /// Wire id (`CommandId` text) used in view trees and as the `keybinds` settings key.
    pub const fn id_str(self) -> &'static str {
        match self {
            Self::SurfaceCustomization => "mode.extensions",
            Self::SurfaceAutomations => "mode.automations",
            Self::SurfaceWorkspace => "mode.workspace",
            Self::SurfaceAccount => "account.open",
            Self::ConversationStop => "conversation.stop",
            Self::ApprovalAllowOnce => "approval.allow-once",
            Self::ApprovalAllowAlways => "approval.allow-always",
            Self::ApprovalDeny => "approval.deny",
            Self::ApprovalDismiss => "approval.dismiss",
            Self::AutomationRunNow => "automation.run-now",
            Self::CustomizationRefresh => "customization.refresh",
            Self::AccountSignOut => "account.sign-out",
        }
    }

    /// The staged command whose wire id is `id`.
    pub fn from_id_str(id: &str) -> Option<StagedCommand> {
        Self::ALL.into_iter().find(|command| command.id_str() == id)
    }

    /// Default chord text it takes when it joins the registry; empty binds nothing. Stopping an
    /// answer and answering an approval are buttons: Escape already returns focus or collapses
    /// the approval bar, and an answer is never one stray keystroke away.
    pub const fn default_keybind(self) -> &'static str {
        match self {
            Self::SurfaceCustomization => "mod+3",
            Self::SurfaceAutomations => "mod+4",
            Self::SurfaceWorkspace => "mod+5",
            Self::SurfaceAccount
            | Self::ConversationStop
            | Self::ApprovalAllowOnce
            | Self::ApprovalAllowAlways
            | Self::ApprovalDeny
            | Self::ApprovalDismiss
            | Self::AutomationRunNow
            | Self::CustomizationRefresh
            | Self::AccountSignOut => "",
        }
    }

    /// The message that names this command in menus, tooltips and the shortcut list.
    pub const fn label(self) -> Message {
        match self {
            Self::SurfaceCustomization => Message::NavCustomization,
            Self::SurfaceAutomations => Message::NavAutomations,
            Self::SurfaceWorkspace => Message::NavWorkspace,
            Self::SurfaceAccount => Message::NavAccount,
            Self::ConversationStop => Message::ConversationStop,
            Self::ApprovalAllowOnce => Message::ApprovalAllowOnce,
            Self::ApprovalAllowAlways => Message::ApprovalAllowAlways,
            Self::ApprovalDeny => Message::ApprovalDeny,
            Self::ApprovalDismiss => Message::ApprovalDismiss,
            Self::AutomationRunNow => Message::AutomationRunNow,
            Self::CustomizationRefresh => Message::CustomizationRefresh,
            Self::AccountSignOut => Message::AccountSignOut,
        }
    }
}

/// A user override in `keybinds` that does not parse; the default stays in effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidKeybind {
    pub command: Command,
    pub spec: String,
}

/// Two commands bound to the same chord on a platform; the first one in [`Command::ALL`] runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeybindConflict {
    pub winner: Command,
    pub shadowed: Command,
}

/// One command's effective shortcut as the shortcut list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutRow {
    pub command: Command,
    /// Platform-styled chord label; empty when unbound.
    pub chord: String,
    /// The user's `keybinds` names this command (a valid override or an unparsable one).
    pub overridden: bool,
}

/// The shortcut list of one platform: every command's effective chord, the overrides that do not
/// parse and the chords two commands share. The composition root builds it for the platform it
/// runs on; pages only show it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShortcutReport {
    pub rows: Vec<ShortcutRow>,
    pub invalid: Vec<InvalidKeybind>,
    pub conflicts: Vec<KeybindConflict>,
}

impl ShortcutReport {
    /// The report for `keybinds` (command id → chord text) on `platform`.
    pub fn new(keybinds: &BTreeMap<String, String>, platform: KeyPlatform) -> ShortcutReport {
        let registry = CommandRegistry::from_overrides(keybinds);
        let rows = Command::ALL
            .into_iter()
            .map(|command| ShortcutRow {
                command,
                chord: registry.shortcut_label(command, platform),
                overridden: keybinds.get(command.id_str()).is_some_and(|spec| !spec.trim().is_empty()),
            })
            .collect();
        ShortcutReport { rows, invalid: registry.invalid().to_vec(), conflicts: registry.conflicts(platform) }
    }

    /// Whether any shown command carries a user override.
    pub fn has_overrides(&self) -> bool {
        self.rows.iter().any(|row| row.overridden)
    }
}

/// Effective shortcuts: defaults merged with the user's overrides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandRegistry {
    bindings: Vec<(Command, Keybind)>,
    invalid: Vec<InvalidKeybind>,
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
    /// the default (`none` unbinds the command); blank entries and ids of other surfaces are
    /// ignored; an override that does not parse keeps the default and is reported.
    pub fn from_overrides(keybinds: &BTreeMap<String, String>) -> Self {
        let mut invalid = Vec::new();
        let bindings = Command::ALL
            .into_iter()
            .map(|command| {
                let default = command.default_keybind().parse::<Keybind>().unwrap_or_default();
                let keybind = match keybinds.get(command.id_str()).map(|spec| spec.trim()) {
                    Some(spec) if !spec.is_empty() => spec.parse::<Keybind>().unwrap_or_else(|_| {
                        invalid.push(InvalidKeybind { command, spec: spec.to_owned() });
                        default
                    }),
                    _ => default,
                };
                (command, keybind)
            })
            .collect();
        Self { bindings, invalid }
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

    /// Overrides that did not parse.
    pub fn invalid(&self) -> &[InvalidKeybind] {
        &self.invalid
    }

    /// Commands that share a chord on `platform`.
    pub fn conflicts(&self, platform: KeyPlatform) -> Vec<KeybindConflict> {
        let mut conflicts = Vec::new();
        for (index, (winner, first)) in self.bindings.iter().enumerate() {
            for (shadowed, second) in self.bindings.iter().skip(index + 1) {
                let shared = first
                    .chords_on(platform)
                    .iter()
                    .any(|chord| second.chords_on(platform).iter().any(|other| chord.same_keys(other, platform)));
                if shared {
                    conflicts.push(KeybindConflict { winner: *winner, shadowed: *shadowed });
                }
            }
        }
        conflicts
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use rune::{Key, Mods};

    use super::*;

    fn press(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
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
        assert_eq!(Command::from_id_str("session.new"), None);
        let registry = CommandRegistry::with_defaults();
        for platform in [KeyPlatform::Mac, KeyPlatform::Windows, KeyPlatform::Linux] {
            assert_eq!(registry.conflicts(platform), Vec::new());
        }
    }

    #[test]
    fn staged_commands_have_unique_ids_and_chords_that_clash_with_nothing() {
        let mut ids = std::collections::BTreeSet::new();
        for command in Command::ALL {
            assert!(ids.insert(command.id_str()));
        }
        for staged in StagedCommand::ALL {
            assert!(CommandId::new(staged.id_str()).is_ok(), "{staged:?}");
            assert!(ids.insert(staged.id_str()), "{staged:?} reuses an id");
            assert_eq!(StagedCommand::from_id_str(staged.id_str()), Some(staged));
            assert_eq!(Command::from_id_str(staged.id_str()), None, "{staged:?} is not run by the shell yet");
        }
        assert_eq!(StagedCommand::from_id_str("mode.chat"), None);
        // Every default chord, current and staged, is distinct on every platform.
        let chords: Vec<(String, Keybind)> = Command::ALL
            .iter()
            .map(|command| (format!("{command:?}"), command.default_keybind()))
            .chain(StagedCommand::ALL.iter().map(|staged| (format!("{staged:?}"), staged.default_keybind())))
            .map(|(name, spec)| (name, spec.parse::<Keybind>().unwrap()))
            .collect();
        for platform in [KeyPlatform::Mac, KeyPlatform::Windows, KeyPlatform::Linux] {
            for (index, (first, a)) in chords.iter().enumerate() {
                for (second, b) in chords.iter().skip(index + 1) {
                    let clash = a
                        .chords_on(platform)
                        .iter()
                        .any(|chord| b.chords_on(platform).iter().any(|other| chord.same_keys(other, platform)));
                    assert!(!clash, "{first} and {second} share a chord on {platform:?}");
                }
            }
        }
        // The surface chords are real chords, not blanks.
        let three = press(Key::Command('3'), Mods::CMD);
        let customization = StagedCommand::SurfaceCustomization.default_keybind().parse::<Keybind>().unwrap();
        assert!(customization.matches_on(&three, KeyPlatform::Mac));
    }

    #[test]
    fn shortcut_report_lists_every_command_with_its_diagnostics() {
        let report = ShortcutReport::new(&BTreeMap::new(), KeyPlatform::Mac);
        assert_eq!(report.rows.len(), Command::ALL.len());
        assert!(report.invalid.is_empty() && report.conflicts.is_empty() && !report.has_overrides());
        let settings = report.rows.iter().find(|row| row.command == Command::SurfaceSettings).unwrap();
        assert_eq!(
            settings.chord,
            CommandRegistry::default().shortcut_label(Command::SurfaceSettings, KeyPlatform::Mac)
        );
        let repair = report.rows.iter().find(|row| row.command == Command::SettingsRepair).unwrap();
        assert_eq!(repair.chord, "", "repair is unbound by default");
        let keybinds = BTreeMap::from([
            (String::from("account.sign-in"), String::from("mod+1")),
            (String::from("theme.toggle"), String::from("mod+shift+")),
            (String::from("mode.models"), String::from("  ")),
            (String::from("session.new"), String::from("mod+n")),
        ]);
        let report = ShortcutReport::new(&keybinds, KeyPlatform::Windows);
        assert!(report.has_overrides());
        let overridden: Vec<Command> = report.rows.iter().filter(|row| row.overridden).map(|row| row.command).collect();
        assert_eq!(overridden, [Command::ThemeToggle, Command::AccountSignIn]);
        assert_eq!(
            report.invalid,
            [InvalidKeybind { command: Command::ThemeToggle, spec: String::from("mod+shift+") }]
        );
        assert_eq!(
            report.conflicts,
            [KeybindConflict { winner: Command::SurfaceConversation, shadowed: Command::AccountSignIn }]
        );
    }

    #[test]
    fn default_shortcuts_resolve_per_platform() {
        let registry = CommandRegistry::default();
        // Bare `cmd` is the platform's primary modifier on every build host.
        let mac_settings = press(Key::Command(','), Mods::CMD);
        assert_eq!(registry.lookup(&mac_settings, KeyPlatform::Mac), Some(Command::SurfaceSettings));
        let win_models = press(Key::Command('2'), Mods::CMD);
        assert_eq!(registry.lookup(&win_models, KeyPlatform::Windows), Some(Command::SurfaceModels));
        let send = press(Key::Enter, Mods::CMD);
        assert_eq!(registry.lookup(&send, KeyPlatform::Linux), Some(Command::ConversationSend));
        let plain_enter = press(Key::Enter, Mods::NONE);
        assert_eq!(registry.lookup(&plain_enter, KeyPlatform::Mac), None);
        let theme = press(Key::Command('l'), Mods::CMD.union(Mods::SHIFT));
        assert_eq!(registry.lookup(&theme, KeyPlatform::Mac), Some(Command::ThemeToggle));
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
            (String::from("mode.models"), String::from("   ")),
            (String::from("session.new"), String::from("mod+shift+s")),
        ]);
        let registry = CommandRegistry::from_overrides(&keybinds);
        let repair = press(Key::Command('r'), Mods::CMD.union(Mods::SHIFT));
        assert_eq!(registry.lookup(&repair, KeyPlatform::Mac), Some(Command::SettingsRepair));
        let theme = press(Key::Command('l'), Mods::CMD.union(Mods::SHIFT));
        assert_eq!(registry.lookup(&theme, KeyPlatform::Mac), None);
        assert_eq!(registry.spec(Command::SurfaceModels, KeyPlatform::Mac), "mod+2");
        assert_eq!(registry.spec(Command::SurfaceConversation, KeyPlatform::Mac), "mod+1");
        assert_eq!(
            registry.invalid(),
            [InvalidKeybind { command: Command::SurfaceConversation, spec: String::from("mod+shift+") }]
        );
        let clash = BTreeMap::from([(String::from("account.sign-in"), String::from("mod+1"))]);
        let registry = CommandRegistry::from_overrides(&clash);
        assert_eq!(
            registry.conflicts(KeyPlatform::Mac),
            [KeybindConflict { winner: Command::SurfaceConversation, shadowed: Command::AccountSignIn }]
        );
        let one = press(Key::Command('1'), Mods::CMD);
        assert_eq!(registry.lookup(&one, KeyPlatform::Mac), Some(Command::SurfaceConversation));
    }
}
