//! Scenario (T03, T05, T15, design §4.7): light or dark. The settings page saves the scheme in the one
//! settings document and every window follows it, also after a restart; the shortcut switches its own window
//! and writes nothing; without either a window follows the operating system as that changes.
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

use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::settings::SettingsWriteError;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_ui::host::{Env, Key, KeyEvent, Mods, Runtime};
use codepuppy_ui::{ColorMode, Message, Node};
use entrypoints::*;
use serde_json::{Value, json};
use support::*;

/// The options of the control, in the order the page lists them.
const SYSTEM: &str = "settings/theme-option#0";
const LIGHT: &str = "settings/theme-option#1";
const DARK: &str = "settings/theme-option#2";

/// A window on the appearance settings, on a computer that is light.
fn window(host: &DesktopHost) -> Runtime<WindowShell> {
    let mut rt = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
    press(&mut rt, "settings/tab-appearance");
    rt
}

/// What the window draws now.
fn looks(rt: &mut Runtime<WindowShell>) -> ColorMode {
    refresh(rt);
    host_of(rt).presented(id_of(rt)).unwrap().theme.mode
}

/// The option the page says is chosen.
fn chosen(rt: &Runtime<WindowShell>) -> Option<usize> {
    match node(rt, "settings/theme")? {
        Node::Listbox { choices, .. } => choices.iter().position(|choice| choice.selected),
        other => panic!("{other:?}"),
    }
}

fn toggle(rt: &mut Runtime<WindowShell>) {
    rt.key(KeyEvent { key: Key::Command('L'), mods: Mods::CMD | Mods::SHIFT });
}

fn stored(world: &World) -> Option<Value> {
    let bytes = std::fs::read(world.root.compose().layout.path(LayoutKey::Settings)).ok()?;
    let document: Value = serde_json::from_slice(&bytes).unwrap();
    Some(document["ui"]["appearance"].clone())
}

#[test]
fn a_scheme_picked_in_the_settings_is_saved_and_the_shortcut_switches_one_window_for_now() {
    let world = World::new("look-saved");
    let host = world.start();
    let (mut first, mut second) = (window(&host), window(&host));
    assert_eq!((looks(&mut first), looks(&mut second)), (ColorMode::Light, ColorMode::Light));

    // The shortcut: this window, and nothing on the disk.
    toggle(&mut second);
    assert_eq!((looks(&mut first), looks(&mut second)), (ColorMode::Light, ColorMode::Dark));
    host.flush_background();
    assert_eq!(stored(&world), None);
    toggle(&mut second);
    assert_eq!(looks(&mut second), ColorMode::Light);

    // Two windows save at once: the scheme of one and the font size of the other.
    press_only(&mut first, DARK);
    press_only(&mut second, "settings/font-size-increase");
    host.flush_background();
    assert_eq!(looks(&mut first), ColorMode::Dark);
    let saved = stored(&world).unwrap();
    assert_eq!((&saved["colorScheme"], &saved["fontSize"]), (&json!("dark"), &json!(15)));
    // The second window was switched for now, and stays so until something is picked in it.
    assert_eq!((chosen(&second), looks(&mut second)), (Some(2), ColorMode::Light));
    let mut third = window(&host);
    assert_eq!(looks(&mut third), ColorMode::Dark, "a new window follows what is saved");
    toggle(&mut first);
    assert_eq!(looks(&mut first), ColorMode::Light);
    press(&mut second, DARK);
    assert_eq!(looks(&mut second), ColorMode::Dark, "picking what is saved already ends the switch as well");
    assert_eq!(looks(&mut first), ColorMode::Light, "of that window only");
    host.shutdown(PATIENCE);
    drop((first, second, third, host));

    // The next start draws its first frame in the saved scheme; nobody's switch is there any more.
    let host = world.start();
    let mut rt = host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0));
    rt.frame(0.0);
    assert_eq!(host.presented(id_of(&rt)).unwrap().theme.mode, ColorMode::Dark);
    drop(rt);

    // Following the system again, a window changes with it.
    let mut rt = window(&host);
    press(&mut rt, SYSTEM);
    assert_eq!((stored(&world).unwrap()["colorScheme"].clone(), looks(&mut rt)), (json!("system"), ColorMode::Light));
    rt.set_system_dark(true);
    assert_eq!(looks(&mut rt), ColorMode::Dark);
    press(&mut rt, LIGHT);
    assert_eq!(looks(&mut rt), ColorMode::Light, "whatever the system is");
    rt.set_system_dark(false);
    toggle(&mut rt);
    assert_eq!(looks(&mut rt), ColorMode::Dark);
}

/// A scheme that could not be saved is not shown: the page says why and every window looks as before, the
/// switched one too. The same press works once the disk takes it.
#[cfg(unix)]
#[test]
fn a_scheme_that_could_not_be_saved_changes_no_window_and_can_be_picked_again() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("look-unsaved");
    let host = world.start();
    let (mut first, mut second) = (window(&host), window(&host));
    press(&mut first, DARK);
    toggle(&mut first);
    let before = stored(&world);
    let allow = |mode| std::fs::set_permissions(&world.root.path, std::fs::Permissions::from_mode(mode)).unwrap();
    allow(0o500);
    press(&mut first, SYSTEM);
    let refused = Some(Message::settings_error(SettingsWriteError::WriteFailed).key());
    until(&mut first, "the refusal", |rt| says(rt, "settings/error") == refused);
    allow(0o700);
    assert_eq!((looks(&mut first), looks(&mut second)), (ColorMode::Light, ColorMode::Dark));
    assert_eq!((stored(&world), chosen(&first)), (before, Some(2)));
    assert_eq!(says(&second, "settings/error"), None, "it was not this window that asked");

    press(&mut first, SYSTEM);
    until(&mut first, "the save", |rt| says(rt, "settings/error").is_none());
    assert_eq!((looks(&mut first), looks(&mut second)), (ColorMode::Light, ColorMode::Light));
    assert_eq!(stored(&world).unwrap()["colorScheme"], "system");
}

/// A document with a scheme this build does not know is not used and not touched. The shortcut still
/// switches its window, and the page says what to do.
#[test]
fn an_unknown_scheme_is_kept_as_it_is_and_nothing_is_saved_over_it() {
    let world = World::new("look-unknown");
    let path = world.root.compose().layout.path(LayoutKey::Settings).to_owned();
    let foreign = br#"{"v":1,"ui":{"appearance":{"fontSize":17,"colorScheme":"sepia"}}}"#;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, foreign).unwrap();
    let host = world.start();
    let mut rt = window(&host);
    host.flush_background();
    assert_eq!(looks(&mut rt), ColorMode::Light);
    assert!(host.settings_snapshot().ui.is_none(), "it is no valid document");
    press(&mut rt, DARK);
    let refused = Some(Message::settings_error(SettingsWriteError::ReadFailed).key());
    until(&mut rt, "the refusal", |rt| says(rt, "settings/error") == refused);
    assert_eq!(looks(&mut rt), ColorMode::Light);
    toggle(&mut rt);
    assert_eq!(looks(&mut rt), ColorMode::Dark);
    assert_eq!(std::fs::read(&path).unwrap(), foreign);
}
