//! Scenario (T05, T08, T24): the frame of a window and its places, on the size a window opens in. What the
//! frame itself does — folding, scrolling, the arrow keys — is held in `codepuppy-ui`; here it stands over
//! the real application.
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

use std::path::Path;

use codepuppy_contracts::entities::AutomationId;
use codepuppy_desktop::bindings::sidebar::{CHATS_KEY, NEW_CHAT_KEY};
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::windows::WINDOW_SIZE;
use codepuppy_desktop::{DesktopHost, Place, Surface, WindowShell};
use codepuppy_ui::frame::{
    ACCOUNT_KEY, BODY_KEY, NOTICE_CLOSE_KEY, NOTICES_KEY, RAIL_EDGE_KEY, RAIL_KEY, SIDEBAR_EDGE_KEY, SIDEBAR_KEY,
    TITLE_BAR_KEY, TITLE_KEY,
};
use codepuppy_ui::host::{Env, Key, Mods, Runtime};
use codepuppy_ui::{Locale, list_item_key};
use entrypoints::*;
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::{CHAT_SEARCH, COMPOSER};
use feature_settings::SettingsSectionTab;
use feature_workspace::{FOLDER_INPUT_KEY, FeatureAction as WorkspaceAction};
use support::*;

/// A window `width` points wide on `surface`.
fn window(host: &DesktopHost, surface: Surface, width: f32) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless((width, WINDOW_SIZE.1), Env::new(false, 2.0)))
}

/// Left, top, right and lower edge of `key` on the screen.
#[track_caller]
fn edges(rt: &Runtime<WindowShell>, key: &str) -> [f32; 4] {
    let [x, y, width, height] = element(rt, key).unwrap_or_else(|| panic!("{key} is not drawn")).rect;
    [x, y, x + width, y + height]
}

fn title(rt: &Runtime<WindowShell>) -> String {
    text_of(rt, TITLE_KEY).unwrap()
}

/// The modes stand under one another at the left edge, the settings and the account at its foot; the
/// sidebar shows where the mode leads and the page fills the rest up to the edge.
#[test]
fn a_window_has_its_modes_at_the_left_then_the_sidebar_and_the_page() {
    let world = World::new("shell-frame");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    let bar = edges(&rt, TITLE_BAR_KEY);
    let modes = [Surface::Conversation, Surface::Customization, Surface::Automations, Surface::Settings];
    let mut below = bar[3];
    for key in modes.map(Surface::tab_key).into_iter().chain([ACCOUNT_KEY]) {
        let [left, top, right, bottom] = edges(&rt, key);
        assert!(left >= 0.0 && right <= 48.0 && top >= below, "{key} at {left}, {top}");
        below = bottom;
    }
    assert!(edges(&rt, Surface::Settings.tab_key())[1] > WINDOW_SIZE.1 / 2.0, "the settings are at the foot");
    let (sidebar, page) = (edges(&rt, SIDEBAR_KEY), edges(&rt, BODY_KEY));
    assert_eq!((sidebar[0], sidebar[2] - sidebar[0]), (48.0, 248.0));
    assert_eq!((page[0], page[2]), (sidebar[2], WINDOW_SIZE.0 - 4.0));
    assert!(element(&rt, RAIL_KEY).is_none(), "the rail is closed until it is asked for");

    for (mode, name) in modes.into_iter().zip(["Chat", "Customize", "Automations", "Settings › General"]) {
        press(&mut rt, mode.tab_key());
        assert!(host.shows(id_of(&rt), mode));
        assert_eq!(title(&rt), name);
        let toggle = element(&rt, Surface::Workspace.tab_key());
        assert_eq!(toggle.is_some(), mode == Surface::Conversation, "the rail belongs to the chat");
    }
    press(&mut rt, ACCOUNT_KEY);
    assert_eq!(title(&rt), "Settings › Account and usage");
}

/// Every section of the settings, the account and the models are entries of one sidebar.
#[test]
fn the_sidebar_of_the_settings_leads_to_every_section_and_says_where_the_window_is() {
    let world = World::new("shell-settings");
    let host = world.start();
    let mut rt = window(&host, Surface::Settings, WINDOW_SIZE.0);
    let mut ways: Vec<&str> = SettingsSectionTab::ALL.map(SettingsSectionTab::tab_key).to_vec();
    ways.extend([Surface::Account.tab_key(), Surface::Models.tab_key()]);
    for way in &ways {
        press(&mut rt, way);
        for other in &ways {
            let is_shown = a11y_node(&rt, other).unwrap().is_selected() == Some(true);
            assert_eq!(is_shown, other == way, "{other} after a press on {way}");
        }
        let name = label_of(&rt, way).unwrap();
        assert_eq!(title(&rt), format!("Settings › {name}"));
    }
    press(&mut rt, SettingsSectionTab::Memory.tab_key());
    assert_eq!(host.settings_section(id_of(&rt)), Some(SettingsSectionTab::Memory));
    assert!(host.shows(id_of(&rt), Surface::Settings), "a section is on the settings page");
}

/// The workspace opens beside the chat, and both take what is typed into them. A press on the same button
/// closes it; going to another mode and back leaves it as it was.
#[test]
fn the_workspace_stands_beside_the_chat() {
    let world = World::new("shell-rail");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    let toggle = Surface::Workspace.tab_key();
    fill(&mut rt, COMPOSER, "beside");
    press(&mut rt, toggle);
    let (page, rail) = (edges(&rt, BODY_KEY), edges(&rt, RAIL_KEY));
    assert_eq!((rail[0], rail[2] - rail[0]), (page[2], 400.0));
    assert!(page[2] - page[0] >= 480.0, "the chat keeps its room");
    assert_eq!(value(&rt, COMPOSER), "beside");
    fill(&mut rt, COMPOSER, " the files");
    press(&mut rt, "workspace/switch");
    fill(&mut rt, feature_workspace::FOLDER_INPUT_KEY, "/typed");
    assert_eq!(value(&rt, COMPOSER), "beside the files");
    assert!(value(&rt, feature_workspace::FOLDER_INPUT_KEY).ends_with("/typed"));

    press(&mut rt, Surface::Automations.tab_key());
    assert!(element(&rt, RAIL_KEY).is_none(), "it belongs to the chat");
    press(&mut rt, Surface::Conversation.tab_key());
    assert!(element(&rt, RAIL_KEY).is_some(), "the chat is as it was left");
    press(&mut rt, toggle);
    assert!(element(&rt, RAIL_KEY).is_none());
    assert!(!host.shows(id_of(&rt), Surface::Workspace));
}

/// A window without room for three columns gives the sidebar up for the rail that was just opened, and has
/// it again when that closes.
#[test]
fn a_narrow_window_gives_one_column_up_for_the_other() {
    let world = World::new("shell-narrow");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, 1000.0);
    let columns = |rt: &Runtime<WindowShell>| [SIDEBAR_KEY, RAIL_KEY].map(|key| element(rt, key).is_some());
    assert_eq!(columns(&rt), [true, false]);
    press(&mut rt, Surface::Workspace.tab_key());
    assert_eq!(columns(&rt), [false, true]);
    press(&mut rt, Surface::Workspace.tab_key());
    assert_eq!(columns(&rt), [true, false]);
    press(&mut rt, Surface::Workspace.tab_key());
    press(&mut rt, Surface::Settings.tab_key());
    assert_eq!(columns(&rt), [true, false], "the settings have room for theirs");
}

/// A press that is refused says why in the corner, over whatever page is open, until it is closed. No page
/// keeps a line of its own for it, and another window hears nothing of it.
#[test]
fn a_press_that_fails_says_so_in_the_corner_until_that_is_closed() {
    let world = World::new("shell-notice");
    let host = world.compose().desktop_host(world.config(None));
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    let mut other = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    assert!(element(&rt, NOTICES_KEY).is_none());
    press(&mut rt, NEW_CHAT_KEY);
    let [left, top, right, bottom] = edges(&rt, NOTICES_KEY);
    assert!(left > WINDOW_SIZE.0 / 2.0 && top > WINDOW_SIZE.1 / 2.0, "{left}, {top}");
    assert_eq!((right, bottom), (WINDOW_SIZE.0 - 24.0, WINDOW_SIZE.1 - 24.0));
    assert!(element(&rt, WINDOW_ERROR_KEY).is_some());
    press(&mut rt, Surface::Settings.tab_key());
    assert!(element(&rt, WINDOW_ERROR_KEY).is_some(), "it stays while the user looks elsewhere");
    refresh(&mut other);
    assert!(element(&other, NOTICES_KEY).is_none());

    press(&mut rt, NOTICE_CLOSE_KEY);
    assert!(element(&rt, NOTICES_KEY).is_none());
    refresh(&mut rt);
    assert_eq!(host.place(id_of(&rt), Place::Notices), None, "it does not come back by itself");
}

/// Two things went wrong: the message was not sent, and later a press failed. Closing what the corner
/// shows shows the other; that one was not read yet.
#[test]
fn closing_a_notice_leaves_the_one_below_it() {
    let world = World::new("shell-notices");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    let said = |rt: &Runtime<WindowShell>| label_of(rt, WINDOW_ERROR_KEY);
    fill(&mut rt, COMPOSER, "not yet");
    press(&mut rt, "conversation/send");
    let unsent = said(&rt).expect("no model to send it to");
    a_press_fails(&world, &mut rt);
    let failed = said(&rt);
    assert_ne!(failed, Some(unsent.clone()), "the later one is on top");
    press(&mut rt, NOTICE_CLOSE_KEY);
    assert_eq!(said(&rt), Some(unsent));
    press(&mut rt, NOTICE_CLOSE_KEY);
    assert_eq!(said(&rt), None);
}

/// Another failure takes the corner while the press on the first notice still waits for its frame. It closes
/// neither of the two that nobody has read yet: the one that came since, and the one below.
#[test]
fn a_press_on_a_notice_closes_none_that_came_since() {
    let world = World::new("shell-notices-since");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    let said = |rt: &Runtime<WindowShell>| label_of(rt, WINDOW_ERROR_KEY);
    fill(&mut rt, COMPOSER, "not yet");
    press(&mut rt, "conversation/send");
    let unsent = said(&rt);
    a_press_fails(&world, &mut rt);
    let failed = said(&rt);
    let gone = AutomationAction::RunNow(AutomationId::new("gone").unwrap());
    host.automation_action(id_of(&rt), gone).unwrap();
    host.flush_background();
    assert_eq!(said(&rt), failed, "it is not drawn yet");
    press(&mut rt, NOTICE_CLOSE_KEY);
    let since = said(&rt);
    assert!(since.is_some() && since != failed && since != unsent, "{since:?}");
    press(&mut rt, NOTICE_CLOSE_KEY);
    assert!(unsent.is_some() && said(&rt) == unsent, "{:?}", said(&rt));
}

/// Two chats can say the same of the last message of each. The window goes to the other one while the press on
/// the notice still waits for its frame: the notice that was read is closed, and not the one that was not.
#[test]
fn a_press_on_a_notice_closes_that_of_the_chat_it_was_drawn_in() {
    let world = World::new("shell-notices-chats");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    let id = id_of(&rt);
    let said = |rt: &Runtime<WindowShell>| label_of(rt, WINDOW_ERROR_KEY);
    // The new chat of a folder. What it brings is there and not drawn yet.
    let go_to = |folder: &str| {
        let path = Path::new(world.directory().as_str()).join(folder);
        std::fs::create_dir_all(&path).unwrap();
        let path = path.to_str().unwrap().to_owned();
        host.workspace_action(id, WorkspaceAction::OpenDirectory { path }).unwrap();
        host.flush_background();
    };
    let mut unsent = None;
    for folder in ["one", "two"] {
        go_to(folder);
        refresh(&mut rt);
        fill(&mut rt, COMPOSER, "not yet");
        press(&mut rt, "conversation/send");
        unsent = said(&rt);
        assert!(unsent.is_some(), "{folder}: no model to send it to");
    }
    go_to("one");
    press(&mut rt, NOTICE_CLOSE_KEY);
    assert_eq!(said(&rt), unsent, "nobody read this one yet");
    go_to("two");
    refresh(&mut rt);
    assert_eq!(said(&rt), None);
}

/// The refresh of the catalog fails without a network; the window is back at the chat then.
fn a_press_fails(world: &World, rt: &mut Runtime<WindowShell>) {
    world.platform.state().offline = true;
    press(rt, Surface::Customization.tab_key());
    press(rt, "customization/tab-connectors");
    press(rt, "customization/refresh");
    press(rt, Surface::Conversation.tab_key());
    assert!(element(rt, NOTICES_KEY).is_some(), "it says so in the corner");
}

/// What can have the focus is read by its name, in the language of the window it is in.
#[test]
fn what_takes_the_focus_is_named_in_the_language_of_its_window() {
    let world = World::new("shell-names");
    let host = world.start();
    let zh = ["左栏", "调整左栏宽度", "右栏", "调整右栏宽度", "未登录"];
    let en = ["Left sidebar", "Resize the left sidebar", "Right sidebar", "Resize the right sidebar", "Not signed in"];
    for (locale, names) in [(Locale::EnUs, en), (Locale::ZhCn, zh)] {
        let opened_in = host.open_window_with(Surface::Conversation, locale, None);
        let mut rt = opened(opened_in.headless(WINDOW_SIZE, Env::new(false, 2.0)));
        press(&mut rt, Surface::Workspace.tab_key());
        let named = [SIDEBAR_KEY, SIDEBAR_EDGE_KEY, RAIL_KEY, RAIL_EDGE_KEY, ACCOUNT_KEY];
        assert_eq!(named.map(|key| label_of(&rt, key).unwrap_or_default()), names);
        assert_accessible(&rt);
    }
}

/// Gives the window that width.
fn widen(rt: &mut Runtime<WindowShell>, width: f32) {
    rt.set_viewport((width, WINDOW_SIZE.1), 2.0);
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

/// How what has the focus goes away.
type Leave = fn(&mut Runtime<WindowShell>);

/// What has the focus can go away: a notice is closed, a column too, a window made narrower has no room
/// for one. The next letter lands where the user was writing.
#[test]
fn the_next_letter_lands_in_the_message_when_what_had_the_focus_is_gone() {
    let world = World::new("shell-focus");
    let host = world.start();
    let close_rail: Leave = |rt| key(rt, Key::Command('b'), Mods::CMD | Mods::SHIFT);
    let cases: [(&str, &str, Leave); 10] = [
        ("the notice closed with the mouse", COMPOSER, |rt| press(rt, NOTICE_CLOSE_KEY)),
        ("Return on the button of the notice", NOTICE_CLOSE_KEY, |rt| key(rt, Key::Enter, Mods::NONE)),
        ("the space bar on it", NOTICE_CLOSE_KEY, |rt| type_text(rt, " ")),
        ("Escape on it", NOTICE_CLOSE_KEY, |rt| key(rt, Key::Escape, Mods::NONE)),
        ("Escape in the message", COMPOSER, |rt| key(rt, Key::Escape, Mods::NONE)),
        ("the rail closed from a field in it", FOLDER_INPUT_KEY, close_rail),
        ("the rail closed from its edge", RAIL_EDGE_KEY, close_rail),
        ("no room for the rail", FOLDER_INPUT_KEY, |rt| widen(rt, 900.0)),
        ("the sidebar closed from its edge", SIDEBAR_EDGE_KEY, |rt| key(rt, Key::Command('b'), Mods::CMD)),
        ("no room for the sidebar", SIDEBAR_EDGE_KEY, |rt| widen(rt, 700.0)),
    ];
    let mut lost = Vec::new();
    for (how, held, leave) in cases {
        let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
        if how.contains("notice") || how.starts_with("Escape") || how.contains("space bar") {
            a_press_fails(&world, &mut rt);
        } else {
            press(&mut rt, Surface::Workspace.tab_key());
            press(&mut rt, "workspace/switch");
        }
        fill(&mut rt, COMPOSER, "a");
        tab_to(&mut rt, held);
        leave(&mut rt);
        type_text(&mut rt, "b");
        let gone = held == COMPOSER || element(&rt, held).is_none();
        if !gone || element(&rt, NOTICES_KEY).is_some() || value(&rt, COMPOSER) != "ab" {
            lost.push((how, value(&rt, COMPOSER), focused(&rt)));
        }
        host.close_window(id_of(&rt));
    }
    assert_eq!(lost, []);
}

/// Whoever writes in a field of the rail goes on there when a notice is closed.
#[test]
fn a_closed_notice_gives_the_focus_back_to_the_field_that_was_written_in() {
    let world = World::new("shell-focus-rail");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    press(&mut rt, Surface::Workspace.tab_key());
    press(&mut rt, "workspace/switch");
    a_press_fails(&world, &mut rt);
    fill(&mut rt, FOLDER_INPUT_KEY, "/a");
    tab_to(&mut rt, NOTICE_CLOSE_KEY);
    key(&mut rt, Key::Enter, Mods::NONE);
    type_text(&mut rt, "b");
    assert!(value(&rt, FOLDER_INPUT_KEY).ends_with("/ab"), "{}", value(&rt, FOLDER_INPUT_KEY));
}

/// The released client's own table: the left and the right column open and close, three modes, no fourth or
/// fifth. The rail stands beside the chat alone, so its shortcut changes nothing elsewhere.
#[test]
fn the_columns_and_the_modes_have_the_shortcuts_of_the_released_client() {
    let world = World::new("shell-shortcuts");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    let columns = |rt: &Runtime<WindowShell>| [SIDEBAR_KEY, RAIL_KEY].map(|key| element(rt, key).is_some());
    let right = Mods::CMD | Mods::SHIFT;
    fill(&mut rt, COMPOSER, "a");
    for (mods, shown) in [
        (Mods::CMD, [false, false]),
        (right, [false, true]),
        (Mods::CMD, [true, true]),
        (right, [true, false]),
        (right, [true, true]),
    ] {
        key(&mut rt, Key::Command('b'), mods);
        assert_eq!(columns(&rt), shown, "{mods:?}");
    }
    for (number, mode) in [('2', Surface::Customization), ('3', Surface::Automations), ('1', Surface::Conversation)] {
        key(&mut rt, Key::Command(number), Mods::CMD);
        assert!(host.shows(id_of(&rt), mode), "{number}");
    }
    key(&mut rt, Key::Command('3'), Mods::CMD);
    key(&mut rt, Key::Command('b'), right);
    assert_eq!((title(&rt).as_str(), columns(&rt)), ("Automations", [true, false]));
    for none in ['4', '5'] {
        key(&mut rt, Key::Command(none), Mods::CMD);
        assert!(host.shows(id_of(&rt), Surface::Automations), "{none}");
    }
    key(&mut rt, Key::Command('1'), Mods::CMD);
    assert_eq!(columns(&rt), [true, true], "the chat is as it was left");
}

/// The search is one shortcut away from every page, and what is typed next is searched for.
#[test]
fn the_search_shortcut_leads_to_the_past_chats() {
    let world = World::new("shell-search");
    let host = world.start();
    let mut rt = window(&host, Surface::Automations, WINDOW_SIZE.0);
    for (typed, holds) in [("first", "first"), (" plan", "first plan")] {
        key(&mut rt, Key::Command('k'), Mods::CMD);
        assert!(host.shows(id_of(&rt), Surface::Conversation));
        type_text(&mut rt, typed);
        assert_eq!(value(&rt, CHAT_SEARCH), holds, "asked for again, it stays as it is");
    }
}

/// A text takes the keys that write in it, the space bar and Return as well, before they press anything. What
/// else a key leads to is done in one place: without that, nothing happens, whatever has the focus.
#[test]
fn a_key_reaches_the_window_once() {
    let world = World::new("shell-key");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    press(&mut rt, COMPOSER);
    ["a", " ", "b"].into_iter().for_each(|letter| type_text(&mut rt, letter));
    assert_eq!(value(&rt, COMPOSER), "a b");
    tab_to(&mut rt, Surface::Settings.tab_key());
    let heard = rt.on_key.take();
    key(&mut rt, Key::Command(','), Mods::CMD);
    assert!(host.shows(id_of(&rt), Surface::Conversation), "a second listener took it");
    rt.on_key = heard;
    key(&mut rt, Key::Command(','), Mods::CMD);
    assert!(host.shows(id_of(&rt), Surface::Settings));
}

/// A column is dragged no wider than the window has room for beside the page, and what a screen reader
/// hears as its most is that.
#[test]
fn a_column_is_dragged_as_wide_as_the_window_has_room_for() {
    let world = World::new("shell-width");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, 850.0);
    let width = |rt: &Runtime<WindowShell>| {
        let [left, _, right, _] = edges(rt, SIDEBAR_KEY);
        right - left
    };
    let [left, _, right, _] = edges(&rt, SIDEBAR_EDGE_KEY);
    let (x, y) = ((left + right) / 2.0, 400.0);
    rt.pointer_down(x, y);
    rt.pointer_move(x + 202.0, y);
    rt.pointer_up(x + 202.0, y);
    widen(&mut rt, 850.0);
    assert_eq!(width(&rt), 322.0, "850 without the modes and the least width of the page");
    let most = a11y_node(&rt, SIDEBAR_EDGE_KEY).unwrap().max_numeric_value();
    widen(&mut rt, WINDOW_SIZE.0);
    assert_eq!((most, width(&rt)), (Some(322.0), 322.0), "nothing wider was kept out of sight");
}

/// The chats of the folder are in the sidebar; a press goes to one, the button starts another, and the
/// entry of the chat the window is in is the one that is marked.
#[test]
fn the_sidebar_lists_the_chats_and_goes_back_to_one() {
    let world = World::new("shell-chats");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    ready_to_chat(&world, &mut rt, "sam");
    send(&world, &mut rt, "The first plan");
    let first = host.chat(id_of(&rt)).unwrap().session;
    assert_eq!(title(&rt), "The first plan");
    press(&mut rt, NEW_CHAT_KEY);
    assert_eq!(title(&rt), "Chat");
    send(&world, &mut rt, "The second plan");

    let entry = |index| list_item_key(CHATS_KEY, index);
    assert_eq!([0, 1].map(|index| label_of(&rt, &entry(index)).unwrap()), ["The second plan", "The first plan"]);
    let marked = |rt: &Runtime<WindowShell>| [0, 1].map(|index| a11y_node(rt, &entry(index)).unwrap().is_selected());
    assert_eq!(marked(&rt), [Some(true), Some(false)]);
    press(&mut rt, &entry(1));
    assert_eq!(host.chat(id_of(&rt)).unwrap().session, first);
    assert_eq!(title(&rt), "The first plan");
    world.nothing_left_this_computer();
}
