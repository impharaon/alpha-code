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
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_ui::components::Component;
use codepuppy_ui::host::{Env, Key, KeyEvent, Mods, Runtime};
use codepuppy_ui::{ColorMode, Command, Message, Node};
use entrypoints::*;
use serde_json::{Value, json};
use support::*;

/// The options of the control, in the order the page lists them.
const SYSTEM: &str = "settings/theme#2";
const LIGHT: &str = "settings/theme#0";
const DARK: &str = "settings/theme#1";
/// The line of the control, which says that what was picked is not saved. The repair is over it.
const LINE: &str = "settings/theme:row";
const REPAIR: &str = "settings/repair";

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
        Node::Component(Component::Segmented(segments)) => segments.chosen,
        other => panic!("{other:?}"),
    }
}

/// Whether the page says that the scheme picked here is not saved.
fn is_unsaved(rt: &Runtime<WindowShell>) -> bool {
    says(rt, LINE) == Some(Message::SettingsThemeUnsaved.key())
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
    press_only(&mut second, "settings/tab-general");
    press_only(&mut second, "settings/font-size:more");
    host.flush_background();
    press_only(&mut second, "settings/tab-appearance");
    assert_eq!(looks(&mut first), ColorMode::Dark);
    let saved = stored(&world).unwrap();
    assert_eq!((&saved["colorScheme"], &saved["fontSize"]), (&json!("dark"), &json!(15)));
    // The second window was switched for now, and stays so until something is picked in it.
    assert_eq!((chosen(&second), looks(&mut second)), (Some(1), ColorMode::Light));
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
    let refused = Some(Message::AppDataNoPermission.key());
    until(&mut first, "the refusal", |rt| says(rt, "settings/error") == refused);
    allow(0o700);
    assert_eq!((looks(&mut first), looks(&mut second)), (ColorMode::Light, ColorMode::Dark));
    assert_eq!((stored(&world), chosen(&first)), (before, Some(1)));
    assert_eq!(says(&second, "settings/error"), None, "it was not this window that asked");

    press(&mut first, SYSTEM);
    until(&mut first, "the save", |rt| says(rt, "settings/error").is_none());
    assert_eq!((looks(&mut first), looks(&mut second)), (ColorMode::Light, ColorMode::Light));
    assert_eq!(stored(&world).unwrap()["colorScheme"], "system");
}

/// The settings name a scheme nobody knows. Where the page says from the start that they are damaged, what is picked is
/// the repair and holds everywhere. Where that came about since, what is picked holds for its window and its line says
/// that it was not saved; the file keeps every byte until the user has it repaired or picks once more, now that the page
/// says so, and from then on the page and the windows show what is saved. The shortcut switches its window all the same.
#[test]
fn a_scheme_picked_in_damaged_settings_repairs_them_once_the_page_says_that_they_are() {
    let foreign: &[u8] = br#"{"v":1,"ui":{"appearance":{"fontSize":17,"colorScheme":"sepia"}}}"#;
    let kept = |world: &World| -> Vec<Vec<u8>> {
        let backups = std::fs::read_dir(world.root.compose().layout.path(LayoutKey::Backups)).unwrap();
        backups.map(|entry| std::fs::read(entry.unwrap().path()).unwrap()).collect()
    };
    for (since_the_start, asks) in [(true, false), (false, true), (false, false)] {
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
        if since_the_start {
            press(&mut picked, DARK);
            until(&mut picked, "the save", |_| stored(&world).unwrap()["colorScheme"] == "dark");
            for rt in [&mut picked, &mut other] {
                assert_eq!(looks(rt), ColorMode::Dark);
                assert_eq!((chosen(rt), is_unsaved(rt), element(rt, REPAIR).is_none()), (Some(1), false, true));
            }
            assert_eq!(kept(&world), [foreign]);
            continue;
        }

        press(&mut picked, DARK);
        assert_eq!(looks(&mut picked), ColorMode::Dark);
        assert_eq!((chosen(&picked), looks(&mut other)), (Some(1), ColorMode::Light));
        assert!(host.settings_snapshot().ui.is_none(), "it is no valid document");
        assert!(is_unsaved(&picked) && !is_unsaved(&other));
        assert_eq!(says(&picked, "settings/error"), None, "said once");
        assert_eq!(out_of_view(&picked, &["settings/theme", LINE, REPAIR]), [""; 0]);
        // A window opened from this one looks like it.
        host.run_command(id_of(&picked), Command::WindowNew).unwrap();
        let mut opened = opened(host.open_windows().pop().unwrap().headless(VIEWPORT, Env::new(false, 2.0)));
        assert_eq!((id_of(&opened) != id_of(&picked), looks(&mut opened)), (true, ColorMode::Dark));
        if !asks {
            // The shortcut goes on from there, and back.
            toggle(&mut picked);
            assert_eq!(looks(&mut picked), ColorMode::Light);
            toggle(&mut picked);
            assert_eq!(looks(&mut picked), ColorMode::Dark);
        }
        host.flush_background();
        assert_eq!(std::fs::read(&path).unwrap(), foreign);

        // The repair takes the defaults; a pick is one with that in it.
        press(&mut picked, if asks { REPAIR } else { LIGHT });
        until(&mut picked, "the repair", |rt| host_of(rt).settings_snapshot().ui.is_some());
        for rt in [&mut picked, &mut other] {
            assert_eq!(looks(rt), ColorMode::Light);
            assert_eq!((chosen(rt), is_unsaved(rt)), (Some(if asks { 2 } else { 0 }), false));
        }
        assert_eq!(kept(&world), [foreign]);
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
    let host = world.start();
    let mut rt = window(&host);
    host.flush_background();
    write(&path, foreign);
    press(&mut rt, DARK);
    assert_eq!((looks(&mut rt), is_unsaved(&rt)), (ColorMode::Dark, true));
    press(&mut rt, REPAIR);
    until(&mut rt, "the repair", |rt| host_of(rt).settings_snapshot().ui.is_some());
    press(&mut rt, LIGHT);
    until(&mut rt, "the save", |_| stored(&world).is_some_and(|look| look["colorScheme"] == "light"));

    write(&path, foreign);
    press(&mut rt, "settings/tab-general");
    press(&mut rt, "settings/font-size:more");
    until(&mut rt, "the settings that cannot be read", |rt| host_of(rt).settings_snapshot().ui.is_none());
    press(&mut rt, "settings/tab-appearance");
    assert_eq!((looks(&mut rt), is_unsaved(&rt)), (ColorMode::Light, false), "nobody picked anything since");
}
