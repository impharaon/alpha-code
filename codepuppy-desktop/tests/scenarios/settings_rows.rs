//! Scenario (S-06 to S-13): the pages 常规, 外观, 通知 and 快捷键. Every row holds in all windows at once and after
//! a restart, and says how its change went; a shortcut is recorded by its keys; settings that cannot be read say
//! so and are made anew by the first change; what the released client does not have is on no page.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::CodePuppySettings;
use codepuppy_desktop::bindings::palette::PALETTE;
use codepuppy_desktop::bindings::problems::PROBLEMS_KEY;
use codepuppy_desktop::{DesktopHost, HostError, Surface, UserFiles, WindowShell};
use codepuppy_platform::system::SystemFailure;
use codepuppy_platform::system::editors::InstalledEditor;
use codepuppy_platform::system::files::{CopyPlace, Handed, SystemFilesPort};
use codepuppy_platform::system::sounds::SoundPort;
use codepuppy_settings::DocumentState;
use codepuppy_storage::resolve_data_layout;
use codepuppy_ui::components::{Component, SaveStatus, SettingRow, palette_row_key};
use codepuppy_ui::host::{Env, Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message, Node, ThemeChoice};
use codepuppy_workspace::{ClearLevel, ClearPhase};
use entrypoints::*;
use feature_settings::{FeatureAction as SettingsAction, SettingsSectionTab};
use support::*;

const VS_CODE: &str = "com.microsoft.VSCode";
const XCODE: &str = "com.apple.dt.Xcode";

/// The editors of a computer. Nothing is opened with them here.
#[derive(Default)]
struct Editors(Mutex<Vec<InstalledEditor>>);

impl Editors {
    fn of(editors: &[(&'static str, &'static str)]) -> Arc<Self> {
        let editors = editors.iter().map(|(id, name)| InstalledEditor { id, name, icon: None });
        Arc::new(Self(Mutex::new(editors.collect())))
    }
}

impl SystemFilesPort for Editors {
    fn editors(&self) -> Vec<InstalledEditor> {
        self.0.lock().unwrap().clone()
    }

    fn open(&self, handed: Handed<'_>, _: Option<&str>) -> Result<(), SystemFailure> {
        panic!("{handed:?} is opened")
    }

    fn look(&self, handed: Handed<'_>) -> Result<(), SystemFailure> {
        panic!("{handed:?} is looked at")
    }

    fn reveal(&self, handed: Handed<'_>) -> Result<(), SystemFailure> {
        panic!("{handed:?} is revealed")
    }

    fn save_copy(&self, from: Handed<'_>, _: &CopyPlace) -> Result<(), SystemFailure> {
        panic!("{from:?} is copied")
    }
}

/// The application on a computer with `editors`.
fn start(world: &World, editors: &Arc<Editors>) -> DesktopHost {
    let mut composed = world.compose();
    composed.environment.user_files = UserFiles { system: Some(editors.clone()), default_folder: None };
    composed.desktop_host(world.config(None))
}

/// A window on the settings, tall enough for the longest page.
fn window(host: &DesktopHost) -> Runtime<WindowShell> {
    opened(host.open_window(Surface::Settings).headless((1280.0, 1600.0), Env::new(false, 2.0)))
}

/// What the page shows, once no row says any more that its change is saved.
fn page(world: &World, rt: &mut Runtime<WindowShell>, tab: &str) -> Node {
    press(rt, tab);
    world.clock.advance_millis(2_000);
    host_of(rt).poll_background();
    refresh(rt);
    host_of(rt).page(id_of(rt)).unwrap()
}

fn row(rt: &Runtime<WindowShell>, key: &str) -> SettingRow {
    match node(rt, key) {
        Some(Node::Component(Component::SettingRow(row))) => *row,
        other => panic!("{key}: {other:?}"),
    }
}

fn settings(host: &DesktopHost) -> CodePuppySettings {
    host.settings_snapshot().ui.unwrap().value
}

/// Presses the key in `place` with `mods`, and lets go of all of them.
fn chord(rt: &mut Runtime<WindowShell>, place: PhysicalKeyCode, letter: char, mods: Mods) {
    let key = if mods.cmd { Key::Command(letter.to_ascii_uppercase()) } else { Key::Text(String::from(letter)) };
    rt.physical_input(PhysicalInput::Modifiers(mods));
    rt.key_with(KeyEvent { key, mods }, place, Some(letter));
    rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
    rt.frame(1.0 / 60.0);
    settle_writes(rt);
}

// ── every row ───────────────────────────────────────────────────────────────────────────────

/// Something the user does in a window, by what it changes.
type Change = (&'static str, &'static str, fn(&mut Runtime<WindowShell>));

fn choose(rt: &mut Runtime<WindowShell>, list: &str, index: usize) {
    press(rt, list);
    let option = format!("{list}#{index}");
    scroll_to(rt, &option);
    press(rt, &option);
}

const GENERAL: &str = "settings/tab-general";
const NOTIFICATIONS: &str = "settings/tab-notifications";
const KEYBINDS: &str = "settings/tab-keybinds";
const SEARCH: &str = "settings/keybind-search";

const CHANGES: [Change; 18] = [
    ("sending while it answers", GENERAL, |rt| press(rt, "settings/followup#1")),
    ("custom agents", GENERAL, |rt| press(rt, "settings/show-custom-agents")),
    ("release notes", GENERAL, |rt| press(rt, "settings/release-notes")),
    ("font size", GENERAL, |rt| press(rt, "settings/font-size:more")),
    ("the editor", GENERAL, |rt| choose(rt, "settings/open-files-with", 2)),
    ("the scheme", "settings/tab-appearance", |rt| press(rt, "settings/theme#1")),
    ("an answer is told", NOTIFICATIONS, |rt| press(rt, "settings/notify-agent")),
    ("a question is told", NOTIFICATIONS, |rt| press(rt, "settings/notify-permissions")),
    ("an error is told", NOTIFICATIONS, |rt| press(rt, "settings/notify-errors")),
    ("the sound of an answer", NOTIFICATIONS, |rt| choose(rt, "settings/sound-agent", 3)),
    ("the sound of a question", NOTIFICATIONS, |rt| choose(rt, "settings/sound-permissions", 4)),
    ("the sound of an error", NOTIFICATIONS, |rt| choose(rt, "settings/sound-errors", 5)),
    ("no sound of an answer", NOTIFICATIONS, |rt| press(rt, "settings/sound-agent-enabled")),
    ("no sound of a question", NOTIFICATIONS, |rt| press(rt, "settings/sound-permissions-enabled")),
    ("no sound of an error", NOTIFICATIONS, |rt| press(rt, "settings/sound-errors-enabled")),
    ("a shortcut", KEYBINDS, |rt| {
        press(rt, SEARCH);
        chord(rt, PhysicalKeyCode::KeyU, 'u', Mods::CMD | Mods::SHIFT);
    }),
    ("the default of a shortcut", KEYBINDS, |rt| press(rt, "settings/keybind-search:reset")),
    ("the language", GENERAL, |rt| choose(rt, "settings/language", 0)),
];

/// Each change is one of the page it is made on, of the same page in the other window, and of the next start.
#[test]
fn every_row_holds_in_every_window_at_once_and_after_a_restart() {
    let world = World::new("rows-every");
    let editors = Editors::of(&[(VS_CODE, "Visual Studio Code"), (XCODE, "Xcode")]);
    let host = start(&world, &editors);
    let (mut here, mut there) = (window(&host), window(&host));
    until(&mut here, "the editors", |_| host.pending_background_jobs() == 0);
    for (what, tab, change) in CHANGES {
        let before = page(&world, &mut here, tab);
        change(&mut here);
        let after = page(&world, &mut here, tab);
        assert_ne!(after, before, "{what} is shown where it was changed");
        assert_eq!(page(&world, &mut there, tab), after, "{what} is shown in the other window");
    }

    let ui = settings(&host);
    assert_eq!(ui.general.followup, PromptDelivery::Steer);
    assert_eq!((ui.appearance.font_size, ui.appearance.color_scheme), (15, ThemeChoice::Dark));
    assert_eq!(ui.general.open_files_with, XCODE);
    assert!(ui.keybinds.is_empty(), "{:?}: a shortcut that was set back is stored no more", ui.keybinds);
    let tabs = [GENERAL, "settings/tab-appearance", NOTIFICATIONS, KEYBINDS];
    let shown = tabs.map(|tab| page(&world, &mut here, tab));
    host.shutdown(PATIENCE);
    drop((here, there, host));

    let host = start(&world, &editors);
    let mut rt = window(&host);
    assert_eq!(host.window(id_of(&rt)).unwrap().locale, Locale::ZhCn, "from its first frame on");
    until(&mut rt, "the editors", |_| host.pending_background_jobs() == 0);
    assert_eq!(settings(&host), ui);
    assert_eq!(tabs.map(|tab| page(&world, &mut rt, tab)), shown);
}

/// The pages have no control the released client has not.
#[test]
fn what_the_released_client_does_not_have_is_on_no_page() {
    let world = World::new("rows-gone");
    let host = start(&world, &Editors::of(&[]));
    let mut rt = window(&host);
    let mut controls = Vec::new();
    for tab in [GENERAL, "settings/tab-appearance", NOTIFICATIONS, KEYBINDS] {
        press(&mut rt, tab);
        let rows = rendered(&rt).into_iter().filter_map(|drawn| drawn.key);
        let is_row = |key: &String| key.ends_with(":row") && !key.starts_with("settings/tab-");
        controls.extend(rows.filter(|key| key.starts_with("settings/") && is_row(key)));
    }
    assert_eq!(
        controls,
        [
            "settings/followup:row",
            "settings/show-custom-agents:row",
            "settings/release-notes:row",
            "settings/language:row",
            "settings/font-size:row",
            "settings/open-files-with:row",
            "settings/theme:row",
            "settings/notify-agent:row",
            "settings/notify-permissions:row",
            "settings/notify-errors:row",
            "settings/sound-agent-enabled:row",
            "settings/sound-agent:row",
            "settings/sound-permissions-enabled:row",
            "settings/sound-permissions:row",
            "settings/sound-errors-enabled:row",
            "settings/sound-errors:row",
            "settings/keybind-session-new:row",
            "settings/keybind-search:row",
            "settings/keybind-stop:row",
            "settings/keybind-workspace:row",
            "settings/keybind-settings-open:row",
            "settings/keybind-sidebar-toggle:row",
            "settings/keybind-rail-toggle:row",
            "settings/keybind-mode-chat:row",
            "settings/keybind-mode-extensions:row",
            "settings/keybind-mode-automations:row",
        ]
    );
}

/// The row shows the change at once, says that it is saved and is quiet again; the other window says nothing.
#[test]
fn a_row_says_that_its_change_is_saved_for_a_moment() {
    let world = World::new("rows-saved");
    let host = start(&world, &Editors::of(&[]));
    let (mut here, there) = (window(&host), window(&host));
    press_only(&mut here, "settings/release-notes");
    let shown = row(&here, "settings/release-notes:row");
    assert!(matches!(shown.status, SaveStatus::Saving | SaveStatus::Saved), "{:?}", shown.status);
    settle_writes(&mut here);
    assert_eq!(row(&here, "settings/release-notes:row").status, SaveStatus::Saved);
    assert_eq!(row(&there, "settings/release-notes:row").status, SaveStatus::Idle);
    assert_eq!(row(&here, "settings/show-custom-agents:row").status, SaveStatus::Idle, "each row has its own");
    world.clock.advance_millis(1_500);
    host.poll_background();
    assert_eq!(row(&here, "settings/release-notes:row").status, SaveStatus::Saved);
    world.clock.advance_millis(200);
    host.poll_background();
    assert_eq!(row(&here, "settings/release-notes:row").status, SaveStatus::Idle);
}

// ── the language ────────────────────────────────────────────────────────────────────────────

fn allow(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// The language is no part of the settings file. One that cannot be written down holds until the end, and its row
/// says so and writes it again.
#[test]
fn a_language_that_is_not_written_down_holds_until_the_end_and_its_row_says_so() {
    const ROW: &str = "settings/language:row";
    let world = World::new("rows-language");
    let host = start(&world, &Editors::of(&[]));
    let (mut here, mut there) = (window(&host), window(&host));
    let app = world.root.compose().layout.path(LayoutKey::App).to_path_buf();
    let folder = app.parent().unwrap().to_path_buf();
    fs::create_dir_all(&folder).unwrap();
    allow(&folder, 0o500);
    choose(&mut here, "settings/language", 0);
    allow(&folder, 0o700);
    refresh(&mut there);
    for rt in [&here, &there] {
        assert_eq!(host.window(id_of(rt)).unwrap().locale, Locale::ZhCn);
        assert_eq!(element(rt, GENERAL).unwrap().label.as_deref(), Some("常规"));
    }
    assert_eq!(says(&here, ROW), Some(Message::SettingsLanguageNotSaved.key()));
    assert_eq!(says(&there, ROW), None);
    press(&mut here, &format!("{ROW}:retry"));
    assert_eq!((says(&here, ROW), row(&here, ROW).status), (None, SaveStatus::Saved));
    assert!(fs::read_to_string(&app).unwrap().contains("zh-CN"));
    assert!(!world.root.compose().layout.path(LayoutKey::Settings).exists(), "the settings are not touched");
}

/// The picked language could not be read as the application started: the windows speak it as soon as it can be.
#[test]
fn a_picked_language_that_could_not_be_read_at_the_start_is_spoken_once_it_can_be() {
    let world = World::new("rows-language-unread");
    let host = start(&world, &Editors::of(&[]));
    choose(&mut window(&host), "settings/language", 0);
    drop(host);
    let app = world.root.compose().layout.path(LayoutKey::App).to_path_buf();
    allow(&app, 0o000);
    let host = start(&world, &Editors::of(&[]));
    allow(&app, 0o600);
    let mut rt = window(&host);
    refresh(&mut rt);
    assert_eq!(host.window(id_of(&rt)).unwrap().locale, Locale::ZhCn);
    assert_eq!(element(&rt, GENERAL).unwrap().label.as_deref(), Some("常规"));
    // One that is picked since is not taken back by what was stored before.
    choose(&mut rt, "settings/language", 1);
    refresh(&mut rt);
    assert_eq!(host.window(id_of(&rt)).unwrap().locale, Locale::EnUs);
}

/// Clearing all data forgets the language as well: the windows are in the one of the system again.
#[test]
fn a_clear_of_all_data_sets_the_language_back() {
    let world = World::new("rows-language-clear");
    let host = start(&world, &Editors::of(&[]));
    let mut rt = window(&host);
    choose(&mut rt, "settings/language", 0);
    assert_eq!(host.window(id_of(&rt)).unwrap().locale, Locale::ZhCn);
    host.clear_as_asked(id_of(&rt), ClearLevel::Data).unwrap();
    until(&mut rt, "the clear", |_| matches!(host.clear_phase(), ClearPhase::Completed { .. }));
    assert_eq!(host.window(id_of(&rt)).unwrap().locale, Locale::EnUs);
    assert_eq!(host.app_state().unwrap().state().language, None);
}

// ── shortcuts ───────────────────────────────────────────────────────────────────────────────

/// The field of the search: whether it listens, what is held and what it says of the keys that were pressed.
fn field(rt: &mut Runtime<WindowShell>) -> (bool, Option<String>, Option<String>) {
    refresh(rt);
    let Some(Node::Component(Component::ShortcutField(field))) = node(rt, SEARCH) else { panic!("no field") };
    let said = field.conflict.map(|said| match said {
        ChoiceLabel::Text(text) => text,
        ChoiceLabel::Message(message) => message.to_owned(),
    });
    (field.is_recording, field.held, said)
}

/// While a shortcut is recorded the keys are only that. One of another command is refused with its name, one
/// that no shortcut can have is refused, Escape leaves it as it was, and the menu and the other window follow.
#[test]
fn a_shortcut_is_recorded_by_its_keys_and_by_nothing_else() {
    let world = World::new("rows-shortcut");
    let host = start(&world, &Editors::of(&[]));
    let mut rt = window(&host);
    press(&mut rt, KEYBINDS);
    let id = id_of(&rt);

    // ⌘, opens nothing while a field listens.
    press(&mut rt, SEARCH);
    assert_eq!(focused(&rt).as_deref(), Some(SEARCH));
    assert_eq!(field(&mut rt), (true, None, None));
    rt.physical_input(PhysicalInput::Modifiers(Mods::CMD | Mods::SHIFT));
    let (is_recording, held, _) = field(&mut rt);
    assert!(is_recording && held.is_some(), "the modifiers that are held are shown: {held:?}");
    rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
    assert_eq!(field(&mut rt), (true, None, None));
    chord(&mut rt, PhysicalKeyCode::Comma, ',', Mods::CMD);
    assert_eq!(host.settings_section(id), Some(SettingsSectionTab::Keybinds), "it is no command now");
    assert_eq!(
        field(&mut rt),
        (true, None, Some(String::from("Already used by “Open settings”"))),
        "it goes on listening"
    );
    chord(&mut rt, PhysicalKeyCode::IntlRo, 'ろ', Mods::NONE);
    let unusable = Message::SettingsKeybindUnusable.key().to_owned();
    assert_eq!(field(&mut rt), (true, None, Some(unusable)));
    assert!(settings(&host).keybinds.is_empty());

    // Escape leaves it and says nothing more; the next key is a command again.
    key(&mut rt, Key::Escape, Mods::NONE);
    assert_eq!(field(&mut rt), (false, None, None));
    assert!(settings(&host).keybinds.is_empty());

    // A key of its own, by where it sits: the letter is that of the keyboard.
    press(&mut rt, SEARCH);
    chord(&mut rt, PhysicalKeyCode::KeyU, 'u', Mods::CMD | Mods::ALT);
    assert_eq!(field(&mut rt), (false, None, None));
    assert_eq!(settings(&host).keybinds.into_values().collect::<Vec<_>>(), ["mod+alt+u"]);

    // The keyboard goes elsewhere, and it hears no more.
    press(&mut rt, SEARCH);
    press(&mut rt, "settings/keybind-stop");
    assert!(!field(&mut rt).0);
    press(&mut rt, SEARCH);
    rt.window_focus(false);
    assert!(!field(&mut rt).0, "another application is in front");
    rt.window_focus(true);

    // All of them back.
    press(&mut rt, "settings/keybinds-reset");
    assert!(settings(&host).keybinds.is_empty());
}

// ── settings that cannot be used ────────────────────────────────────────────────────────────

/// Damaged settings are shown as the defaults, with the reason above them. Another row refuses without
/// overwriting or backing up the file; only explicit repair puts the old file aside and rebuilds defaults
/// while keeping usable sections (`endpoints`), after which subsequent changes save normally.
#[test]
fn a_change_makes_damaged_settings_anew_from_the_defaults_and_is_kept() {
    let damaged: &[u8] = br#"{"v":1,"ui":{"general":{"followup":"later"}},"endpoints":{"web":"https://kept.test"}}"#;
    let world = World::new("rows-damaged");
    let layout = world.root.compose().layout;
    let path = layout.path(LayoutKey::Settings).to_path_buf();
    write(&path, damaged);
    let host = start(&world, &Editors::of(&[]));
    let mut rt = window(&host);
    assert_eq!(host.settings_snapshot().state, DocumentState::UiInvalid);
    assert_eq!(says(&rt, "settings/health"), Some(Message::SettingsHealthCorrupt.key()));
    assert!(element(&rt, "settings/repair").is_some());
    assert_eq!(value(&rt, "settings/font-size"), "14");

    // Pressing a normal row while damaged refuses instead of silently resetting.
    press(&mut rt, "settings/font-size:more");
    assert_eq!(host.settings_snapshot().state, DocumentState::UiInvalid);
    assert_eq!(fs::read(&path).unwrap(), damaged);
    let font_row = row(&rt, "settings/font-size:row");
    assert_eq!(font_row.status, SaveStatus::Error);
    assert_eq!(font_row.error, Some(Message::SettingsErrorNeedsRepair.into()));
    let backups_before = fs::read_dir(layout.path(LayoutKey::Backups)).map_or(0, Iterator::count);
    assert_eq!(backups_before, 0);

    // Explicit repair puts aside the exact damaged bytes, rebuilds defaults and keeps `endpoints`.
    press(&mut rt, "settings/repair");
    assert_eq!(says(&rt, "settings/health"), None);
    assert_eq!(settings(&host), CodePuppySettings::default());
    assert_eq!(host.settings_snapshot().endpoints.unwrap().web.as_deref(), Some("https://kept.test"));
    let backups = fs::read_dir(layout.path(LayoutKey::Backups)).unwrap();
    let kept: Vec<Vec<u8>> = backups.map(|entry| fs::read(entry.unwrap().path()).unwrap()).collect();
    assert_eq!(kept, [damaged]);

    // After explicit repair, retrying or pressing the row saves cleanly.
    press(&mut rt, "settings/font-size:row:retry");
    let mut expected = CodePuppySettings::default();
    expected.appearance.font_size = 15;
    assert_eq!(settings(&host), expected);
}

/// The file the released client 0.3.10 stored (see `codepuppy-settings/testdata`). The window shows its size and its
/// shortcut and says nothing of damage; the theme, which that client keeps elsewhere, is picked here. That save
/// leaves out what this application does not know.
#[test]
fn the_settings_of_the_released_client_are_read_and_the_next_change_leaves_the_rest_out() {
    const RELEASED: &[u8] = include_bytes!("../../crates/codepuppy-settings/testdata/released-0.3.10-settings.json");
    let world = World::new("rows-released");
    let layout = world.root.compose().layout;
    let path = layout.path(LayoutKey::Settings).to_path_buf();
    write(&path, RELEASED);
    let host = start(&world, &Editors::of(&[]));
    let mut rt = window(&host);
    let mut expected = CodePuppySettings::default();
    expected.appearance.font_size = 18;
    expected.general.followup = PromptDelivery::Steer;
    expected.general.show_custom_agents = false;
    expected.memory.max_items = 8;
    expected.keybinds.insert(String::from("session.new"), String::from("mod+shift+n"));
    assert_eq!(settings(&host), expected);
    for tab in SettingsSectionTab::ALL {
        host.settings_action(id_of(&rt), SettingsAction::SelectSection(tab)).unwrap();
        refresh(&mut rt);
        assert_eq!((says(&rt, "settings/health"), element(&rt, "settings/repair").is_some()), (None, false), "{tab:?}");
    }
    host.settings_action(id_of(&rt), SettingsAction::SelectSection(SettingsSectionTab::General)).unwrap();
    refresh(&mut rt);
    assert_eq!(value(&rt, "settings/font-size"), "18");
    assert_eq!(fs::read(&path).unwrap(), RELEASED, "nothing is written before something is changed");

    host.settings_action(id_of(&rt), SettingsAction::SelectSection(SettingsSectionTab::Appearance)).unwrap();
    refresh(&mut rt);
    press(&mut rt, "settings/theme#1");
    expected.appearance.color_scheme = ThemeChoice::Dark;
    assert_eq!(settings(&host), expected);
    let stored = fs::read_to_string(&path).unwrap();
    for left_out in ["autoApprove", "mono", "showReasoningSummaries", "mobileTitlebarPosition"] {
        assert!(!stored.contains(left_out), "{left_out}: {stored}");
    }
    assert!(!layout.path(LayoutKey::Backups).exists(), "there was nothing to put aside");
    drop((rt, host));
    assert_eq!(settings(&start(&world, &Editors::of(&[]))), expected);
}

/// Settings that are not read say so and are read again on request. The language, which is no part of them, can
/// be picked meanwhile.
#[test]
fn settings_that_are_not_read_are_read_again_on_request() {
    let world = World::new("rows-unread");
    let path = world.root.compose().layout.path(LayoutKey::Settings).to_path_buf();
    write(&path, br#"{"v":1,"ui":{"appearance":{"fontSize":17}}}"#);
    allow(&path, 0o000);
    let host = start(&world, &Editors::of(&[]));
    let mut rt = window(&host);
    assert_eq!(says(&rt, "settings/health"), Some(Message::SettingsHealthUnread.key()));
    assert!(element(&rt, "settings/font-size").is_none() && element(&rt, "settings/repair").is_none());
    choose(&mut rt, "settings/language", 0);
    assert_eq!(host.window(id_of(&rt)).unwrap().locale, Locale::ZhCn);
    press(&mut rt, "settings/reload");
    assert!(says(&rt, "settings/health").is_some(), "still not");
    allow(&path, 0o600);
    press(&mut rt, "settings/reload");
    assert_eq!((says(&rt, "settings/health"), value(&rt, "settings/font-size").as_str()), (None, "17"));
}

/// What another program writes into the settings counts once the user is back in the application, or looks at the
/// settings, and a change they make then leaves it as it is. While that cannot be read, the page says so of what it
/// shows.
#[test]
fn what_another_program_wrote_into_the_settings_counts_when_the_user_looks() {
    let world = World::new("rows-elsewhere");
    let path = world.root.compose().layout.path(LayoutKey::Settings).to_path_buf();
    let host = start(&world, &Editors::of(&[]));
    let mut rt = window(&host);
    let size = |rt: &mut Runtime<WindowShell>| {
        settle_writes(rt);
        value(rt, "settings/font-size")
    };
    assert_ne!(size(&mut rt), "17");
    write(&path, br#"{"v":1,"ui":{"appearance":{"fontSize":17}}}"#);
    rt.window_focus(false);
    rt.window_focus(true);
    assert_eq!(size(&mut rt), "17");
    press(&mut rt, "settings/followup#1");
    let ui = settings(&host);
    assert_eq!((ui.appearance.font_size, ui.general.followup), (17, PromptDelivery::Steer));

    go(&mut rt, Surface::Conversation);
    write(&path, br#"{"v":1,"ui":{"appearance":{"fontSize":18}}}"#);
    go(&mut rt, Surface::Settings);
    assert_eq!(size(&mut rt), "18");

    go(&mut rt, Surface::Conversation);
    write(&path, br#"{"v":1,"ui":{"appearance":{"fontSize":19}}}"#);
    allow(&path, 0o000);
    go(&mut rt, Surface::Settings);
    let shown = (size(&mut rt), says(&rt, "settings/health"));
    allow(&path, 0o600);
    assert_eq!(shown, (String::from("18"), Some(Message::SettingsHealthUnread.key())));
    press(&mut rt, "settings/reload");
    assert_eq!((size(&mut rt).as_str(), says(&rt, "settings/health")), ("19", None));
}

// ── editors and sounds ──────────────────────────────────────────────────────────────────────

/// The list has the editors that are here, looked for again whenever the page is shown; the one that is chosen
/// stays in it when it is gone.
#[test]
fn files_are_opened_with_an_editor_that_is_here() {
    let world = World::new("rows-editors");
    let editors = Editors::of(&[(VS_CODE, "Visual Studio Code"), (XCODE, "Xcode")]);
    let host = start(&world, &editors);
    let mut rt = window(&host);
    let listed = |rt: &mut Runtime<WindowShell>| {
        refresh(rt);
        let Some(Node::Component(Component::Select(list))) = node(rt, "settings/open-files-with") else {
            panic!("no list")
        };
        let names: Vec<String> = list.items.iter().skip(1).map(|item| format!("{:?}", item.label)).collect();
        (names, list.chosen)
    };
    let name = |name: &str| format!("Text({name:?})");
    assert_eq!(listed(&mut rt), (vec![name("Visual Studio Code"), name("Xcode")], Some(0)));
    choose(&mut rt, "settings/open-files-with", 1);
    assert_eq!(settings(&host).general.open_files_with, VS_CODE);
    editors.0.lock().unwrap().remove(0);
    press(&mut rt, KEYBINDS);
    press(&mut rt, GENERAL);
    assert_eq!(listed(&mut rt), (vec![name("Xcode"), name("Visual Studio Code")], Some(2)));
    choose(&mut rt, "settings/open-files-with", 0);
    assert_eq!(settings(&host).general.open_files_with, "");
    assert_eq!(listed(&mut rt), (vec![name("Xcode")], Some(0)));
}

/// Another window finds an editor gone while the list is open here. What is pressed is what the row said.
#[test]
fn an_editor_is_the_one_its_row_showed() {
    let world = World::new("rows-editors-gone");
    let editors = Editors::of(&[(VS_CODE, "Visual Studio Code"), (XCODE, "Xcode"), ("dev.zed.Zed", "Zed")]);
    let host = start(&world, &editors);
    let (mut here, mut there) = (window(&host), window(&host));
    refresh(&mut here);
    press(&mut here, "settings/open-files-with");
    scroll_to(&mut here, "settings/open-files-with#2");
    editors.0.lock().unwrap().remove(0);
    press(&mut there, KEYBINDS);
    press(&mut there, GENERAL);
    refresh(&mut there);
    // This window has drawn nothing since.
    press(&mut here, "settings/open-files-with#2");
    assert_eq!(settings(&host).general.open_files_with, XCODE);
}

/// What would play the sounds. They are only written down, or refused.
#[derive(Default)]
struct Sounds {
    played: Mutex<Vec<String>>,
    refuses: Mutex<bool>,
}

impl SoundPort for Sounds {
    fn play(&self, sound: &str) -> Result<(), SystemFailure> {
        self.played.lock().unwrap().push(sound.to_owned());
        if *self.refuses.lock().unwrap() { Err(SystemFailure::Unsupported) } else { Ok(()) }
    }
}

/// Each sound can be tried, the one that is chosen now; one that is not heard is told.
#[test]
fn a_sound_is_tried_before_it_is_kept() {
    let world = World::new("rows-sounds");
    let host = start(&world, &Editors::of(&[]));
    let mut rt = window(&host);
    press(&mut rt, NOTIFICATIONS);
    assert!(element(&rt, "settings/sound-agent-try").is_none(), "nothing here plays a sound");
    let sounds = Arc::new(Sounds::default());
    host.connect_sounds(sounds.clone());
    refresh(&mut rt);
    let default = settings(&host).sounds;
    press(&mut rt, "settings/sound-agent-try");
    choose(&mut rt, "settings/sound-errors", 0);
    press(&mut rt, "settings/sound-errors-try");
    let chosen = settings(&host).sounds.errors;
    assert_ne!(chosen, default.errors);
    assert_eq!(*sounds.played.lock().unwrap(), [default.agent, chosen]);
    assert_eq!(host.job_error(id_of(&rt)), None);
    *sounds.refuses.lock().unwrap() = true;
    press(&mut rt, "settings/sound-agent-try");
    assert_eq!(host.job_error(id_of(&rt)), Some(HostError::OperationRefused(Message::SettingsSoundNotPlayed)));
    host.settings_action(id_of(&rt), SettingsAction::Reload).unwrap();
}

// ── what does not work ──────────────────────────────────────────────────────────────────────

/// Searches for `text` with the shortcut and returns the name of what fits best.
/// How much the application keeps is looked up as the page opens. What no extension needs any more goes with a press on
/// 立即回收, what is installed stays, and the page says what became of it (`StorageSection.tsx` of the released client).
#[test]
fn what_no_extension_needs_is_freed_where_the_page_says_how_much_is_kept() {
    const LEFT: usize = 3_000_000;
    let world = World::new("rows-storage");
    let host = start(&world, &Editors::of(&[]));
    let layout = resolve_data_layout(&world.root.layout()).unwrap();
    let kit = packages::dev_kit();
    packages::install_with_skills(&host, &layout, &packages::install(&kit, false, false));
    let folder = layout.path(LayoutKey::Packages);
    let there = || {
        let folders = [folder, layout.path(LayoutKey::Runtime)];
        folders.into_iter().flat_map(|at| fs::read_dir(at).into_iter().flatten().flatten()).count()
    };
    let (own, installed) = (there(), folder.join(packages::unprefixed(&kit["treeDigest"]).to_hex()));
    assert!(own > 0 && installed.exists());
    let left = folder.join("0".repeat(64));
    fs::create_dir_all(&left).unwrap();
    fs::write(left.join("large"), vec![b'x'; LEFT]).unwrap();

    let mut rt = window(&host);
    press(&mut rt, "settings/tab-memory");
    let says = |rt: &Runtime<WindowShell>| match row(rt, "settings/storage-unneeded").description {
        Some(ChoiceLabel::Text(said)) => said,
        other => panic!("{other:?}"),
    };
    let stays = "Installed extensions stay as they are";
    let extensions = |rt: &Runtime<WindowShell>| match node(rt, "settings/storage-usage") {
        Some(Node::Component(Component::StackedMeter(meter))) => meter.parts[1].value,
        other => panic!("{other:?}"),
    };
    until(&mut rt, "the look", |rt| says(rt) == format!("1 can go · {} in all · {stays}", own + 1));
    let before = extensions(&rt);
    assert!(before > LEFT as u64, "{before}");
    press(&mut rt, "settings/storage-free");
    until(&mut rt, "what became of it", |rt| says(rt) == format!("1 removed · {own} in all · {stays}"));
    assert_eq!((left.exists(), installed.exists(), there()), (false, true, own));
    assert_eq!(before - extensions(&rt), LEFT as u64);
    // There is nothing more to free, and another look says so.
    press_only(&mut rt, "settings/storage-free");
    assert!(says(&rt).starts_with("1 removed"));
    press(&mut rt, "settings/storage-check");
    until(&mut rt, "another look", |rt| says(rt) == format!("0 can go · {own} in all · {stays}"));
}

fn search(rt: &mut Runtime<WindowShell>, text: &str) -> String {
    key(rt, Key::Command('k'), Mods::CMD);
    type_text(rt, text);
    label_of(rt, &palette_row_key(PALETTE, 0)).unwrap()
}

/// The platform answers without its models and none are kept (`catalog-problem-watcher.tsx`). The page 诊断与恢复
/// lists it, the sidebar counts it, the title bar has it on every page and the search finds it, each with the same
/// button; as soon as the models came it is gone from all of them.
#[test]
fn a_problem_is_listed_wherever_the_user_looks_until_it_is_solved() {
    const MODELS: &str = "GET /v1/models";
    const LISTED: &str = "settings/problem/app/models-missing";
    const DIAGNOSTICS: &str = "settings/tab-diagnostics";
    let world = World::new("rows-problems");
    let host = start(&world, &Editors::of(&[]));
    let mut rt = window(&host);
    press(&mut rt, DIAGNOSTICS);
    let is_well =
        |rt: &Runtime<WindowShell>| element(rt, "settings/all-well").is_some() && element(rt, PROBLEMS_KEY).is_none();
    assert!(is_well(&rt));

    world.platform.state().account_errors.insert(String::from(MODELS), 503);
    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    gives_up_on_the_models(&world, &mut rt);
    until(&mut rt, "the answer", |rt| element(rt, PROBLEMS_KEY).is_some());
    let mut there = window(&host);
    press(&mut there, DIAGNOSTICS);
    let words = I18nCatalog::new(host.window(id_of(&rt)).unwrap().locale);
    let counted = |words_for| Some(words.filled(words_for, "1"));
    assert_eq!(label_of(&rt, PROBLEMS_KEY), counted(Message::ProblemsUnsolved));
    assert_eq!(label_of(&there, &format!("{DIAGNOSTICS}:count")), counted(Message::ProblemsCount));
    let listed = row(&there, &format!("{LISTED}:row"));
    assert_eq!(listed.title, ChoiceLabel::from(words.text(Message::ProblemModels).to_owned()));
    assert_eq!(listed.description, Some(Message::ProblemServer.into()));
    assert!(element(&there, "settings/all-well").is_none());

    // Each of the three asks again, and one that does not help leaves it where it is.
    let mut asked = world.platform.count(MODELS);
    let mut asks_again = |rt: &mut Runtime<WindowShell>, press: &dyn Fn(&mut Runtime<WindowShell>)| {
        press(rt);
        asked += 1;
        until(rt, "the answer", |_| host.pending_background_jobs() == 0 && world.platform.count(MODELS) == asked);
    };
    asks_again(&mut there, &|there| press_only(there, LISTED));
    assert!(element(&there, LISTED).is_some());
    asks_again(&mut there, &|there| {
        let title = words.text(Message::ProblemModels);
        assert!(search(there, title).starts_with(title));
        key(there, Key::Enter, Mods::NONE);
    });
    assert!(element(&there, LISTED).is_some());
    world.platform.state().account_errors.clear();
    asks_again(&mut rt, &|rt| {
        press_only(rt, PROBLEMS_KEY);
        press_only(rt, "app/problems-list/app/models-missing-solve");
    });
    refresh(&mut there);
    assert!(is_well(&there), "both windows know");
    assert!(element(&rt, PROBLEMS_KEY).is_none());
    assert!(element(&there, &format!("{DIAGNOSTICS}:count")).is_none());
}

/// If the user mends a damaged `settings.json` outside without focusing/reloading first, pressing any row keeps
/// all of their mended preferences and applies only the pressed change (never resetting the file from defaults).
/// If the file is still damaged on disk, pressing another row refuses with `SettingsErrorNeedsRepair` without
/// silently resetting or quarantining the file.
#[test]
fn mending_damaged_settings_outside_keeps_them_when_a_row_is_changed() {
    let custom = |font_size: u32| {
        serde_json::to_vec(&serde_json::json!({
            "v": 1,
            "ui": {
                "general": {
                    "releaseNotes": true,
                    "followup": "queue",
                    "showCustomAgents": false,
                    "openFilesWith": ""
                },
                "appearance": { "fontSize": font_size, "colorScheme": "system" },
                "keybinds": { "session.new": "mod+shift+n" },
                "memory": { "inject": true, "maxItems": 5 },
                "models": { "newChat": "platform/fable" },
                "notifications": { "agent": false, "permissions": true, "errors": false },
                "sounds": {
                    "agentEnabled": true,
                    "agent": "staplebops-01",
                    "permissionsEnabled": true,
                    "permissions": "staplebops-02",
                    "errorsEnabled": true,
                    "errors": "nope-03"
                }
            }
        }))
        .unwrap()
    };

    // Case 1: externally mended while window stayed in foreground showing the old corrupt snapshot.
    let world = World::new("rows-mended-outside");
    let layout = world.root.compose().layout;
    let path = layout.path(LayoutKey::Settings).to_path_buf();
    write(&path, &custom(99));
    let host = start(&world, &Editors::of(&[]));
    let mut rt = window(&host);
    assert_eq!(host.settings_snapshot().state, DocumentState::UiInvalid);
    assert_eq!(says(&rt, "settings/health"), Some(Message::SettingsHealthCorrupt.key()));

    // User fixes fontSize to 16 in an external editor without losing focus or reloading.
    write(&path, &custom(16));
    press(&mut rt, "settings/followup#1");

    let saved = settings(&host);
    assert_eq!(saved.general.followup, PromptDelivery::Steer);
    assert_eq!(saved.appearance.font_size, 16, "mended font size must be kept");
    assert_eq!(saved.keybinds.get("session.new").map(String::as_str), Some("mod+shift+n"), "keybinds kept");
    assert_eq!(saved.models.new_chat, "platform/fable", "default model kept");
    assert!(!saved.notifications.agent, "notification switch kept");
    let backups = fs::read_dir(layout.path(LayoutKey::Backups)).map_or(0, Iterator::count);
    assert_eq!(backups, 0, "no corrupt backup should be written for a healthy mended file");

    // Case 2: file is still damaged on disk — pressing a row refuses and never silently resets it.
    let world2 = World::new("rows-still-damaged");
    let layout2 = world2.root.compose().layout;
    let path2 = layout2.path(LayoutKey::Settings).to_path_buf();
    let broken = custom(99);
    write(&path2, &broken);
    let host2 = start(&world2, &Editors::of(&[]));
    let mut rt2 = window(&host2);
    assert_eq!(host2.settings_snapshot().state, DocumentState::UiInvalid);
    press(&mut rt2, "settings/followup#1");
    assert_eq!(host2.settings_snapshot().state, DocumentState::UiInvalid);
    assert_eq!(fs::read(&path2).unwrap(), broken, "damaged file must not be overwritten by another row");
    let backups2 = fs::read_dir(layout2.path(LayoutKey::Backups)).map_or(0, Iterator::count);
    assert_eq!(backups2, 0, "no backup before explicit repair");
    let followup_row = row(&rt2, "settings/followup:row");
    assert_eq!(followup_row.status, SaveStatus::Error);
    assert_eq!(followup_row.error, Some(Message::SettingsErrorNeedsRepair.into()));
}
