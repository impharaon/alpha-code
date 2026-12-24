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
use codepuppy_ui::{ColorMode, Command, Message, Node};
use entrypoints::*;
use serde_json::{Value, json};
use support::*;

/// The options of the control, in the order the page lists them.
const SYSTEM: &str = "settings/theme-option#0";
const LIGHT: &str = "settings/theme-option#1";
const DARK: &str = "settings/theme-option#2";
/// Says that what was picked is not saved, and offers the repair, in the line of the control.
const UNSAVED: &str = "settings/theme-unsaved";
const REPAIR: &str = "settings/theme-repair";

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

/// Whether the page says that the scheme picked here is not saved.
fn is_unsaved(rt: &Runtime<WindowShell>) -> bool {
    matches!(node(rt, UNSAVED), Some(Node::Badge { .. }))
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

/// The shortcut is for the window it was pressed in: one opened from there looks like what is saved.
#[test]
fn a_window_opened_from_a_switched_one_follows_what_is_saved() {
    let world = World::new("look-new-window");
    let host = world.start();
    let mut switched = window(&host);
    press(&mut switched, DARK);
    toggle(&mut switched);
    assert_eq!(looks(&mut switched), ColorMode::Light);

    host.run_command(id_of(&switched), Command::WindowNew).unwrap();
    let mut new = opened(host.open_windows().pop().unwrap().headless(VIEWPORT, Env::new(false, 2.0)));
    assert_ne!(id_of(&new), id_of(&switched));
    assert_eq!((looks(&mut new), looks(&mut switched)), (ColorMode::Dark, ColorMode::Light));
    // It follows the next choice as well, which nobody made in it.
    go(&mut new, Surface::Settings);
    press(&mut switched, LIGHT);
    assert_eq!(looks(&mut new), ColorMode::Light);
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
/// The settings name a scheme nobody knows, from the start or since the window opened. What is picked then
/// holds for that window and its line says that it was not saved; the file keeps every byte until the user
/// has it repaired, and from then on the page and the windows show what is saved.
#[test]
fn a_scheme_picked_while_the_settings_cannot_be_read_holds_for_its_window_until_they_are_repaired() {
    let foreign: &[u8] = br#"{"v":1,"ui":{"appearance":{"fontSize":17,"colorScheme":"sepia"}}}"#;
    for since_the_start in [true, false] {
        let world = World::new("look-unknown");
        let path = world.root.compose().layout.path(LayoutKey::Settings).to_owned();
        let spoil = || write(&path, foreign);
        if since_the_start {
            spoil();
        }
        let host = world.start();
        let (mut picked, mut other) = (window(&host), window(&host));
        host.flush_background();
        if !since_the_start {
            spoil();
        }
        assert_eq!((looks(&mut picked), is_unsaved(&picked)), (ColorMode::Light, false));

        press(&mut picked, DARK);
        assert_eq!(looks(&mut picked), ColorMode::Dark);
        assert_eq!((chosen(&picked), looks(&mut other)), (Some(2), ColorMode::Light));
        assert!(host.settings_snapshot().ui.is_none(), "it is no valid document");
        assert!(is_unsaved(&picked) && !is_unsaved(&other));
        assert_eq!(says(&picked, "settings/error"), None, "said once");
        let [control, unsaved, repair] =
            ["settings/theme", UNSAVED, REPAIR].map(|key| element(&picked, key).unwrap().rect);
        assert!(control[1] + control[3] <= unsaved[1], "under the options: {control:?} {unsaved:?}");
        let middle = |rect: [f32; 4]| rect[1] + rect[3] / 2.0;
        assert!((middle(unsaved) - middle(repair)).abs() < 1.0, "in one line: {unsaved:?} {repair:?}");
        assert_eq!(out_of_view(&picked, &["settings/theme", UNSAVED, REPAIR]), [""; 0]);
        // A window opened from this one looks like it.
        host.run_command(id_of(&picked), Command::WindowNew).unwrap();
        let mut opened = opened(host.open_windows().pop().unwrap().headless(VIEWPORT, Env::new(false, 2.0)));
        assert_eq!((id_of(&opened) != id_of(&picked), looks(&mut opened)), (true, ColorMode::Dark));
        // The shortcut goes on from there, and back.
        toggle(&mut picked);
        assert_eq!(looks(&mut picked), ColorMode::Light);
        toggle(&mut picked);
        assert_eq!(looks(&mut picked), ColorMode::Dark);
        press(&mut picked, LIGHT);
        assert_eq!(looks(&mut picked), ColorMode::Light);
        press(&mut picked, DARK);
        assert_eq!(looks(&mut picked), ColorMode::Dark);
        host.flush_background();
        assert_eq!(std::fs::read(&path).unwrap(), foreign);

        press(&mut picked, REPAIR);
        until(&mut picked, "the repair", |rt| host_of(rt).settings_snapshot().ui.is_some());
        for rt in [&mut picked, &mut other] {
            assert_eq!(looks(rt), ColorMode::Light);
            assert_eq!((chosen(rt), is_unsaved(rt)), (Some(0), false));
        }
        press(&mut picked, DARK);
        assert_eq!(looks(&mut picked), ColorMode::Dark);
        assert_eq!(
            (looks(&mut other), stored(&world).unwrap()["colorScheme"].clone()),
            (ColorMode::Dark, json!("dark"))
        );
    }
}

/// A scheme that was not saved is over once one was: it does not come back, nor what its line says, when the
/// settings cannot be read another time.
#[test]
fn a_scheme_that_was_not_saved_does_not_come_back_after_one_that_was() {
    let foreign: &[u8] = br#"{"v":1,"ui":{"appearance":{"fontSize":17,"colorScheme":"sepia"}}}"#;
    let world = World::new("look-over");
    let path = world.root.compose().layout.path(LayoutKey::Settings).to_owned();
    write(&path, foreign);
    let host = world.start();
    let mut rt = window(&host);
    press(&mut rt, DARK);
    assert_eq!((looks(&mut rt), is_unsaved(&rt)), (ColorMode::Dark, true));
    press(&mut rt, REPAIR);
    until(&mut rt, "the repair", |rt| host_of(rt).settings_snapshot().ui.is_some());
    press(&mut rt, LIGHT);
    until(&mut rt, "the save", |_| stored(&world).is_some_and(|look| look["colorScheme"] == "light"));

    write(&path, foreign);
    press(&mut rt, "settings/font-size-increase");
    until(&mut rt, "the settings that cannot be read", |rt| host_of(rt).settings_snapshot().ui.is_none());
    assert_eq!((looks(&mut rt), is_unsaved(&rt)), (ColorMode::Light, false), "nobody picked anything since");
}
