//! Scenario (T05, T08, T24): the frame of a window and its places, on the size a window opens in. What the
//! frame itself does — folding, scrolling, the arrow keys — is held in `codepuppy-ui`; here it stands over
//! the real application.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use codepuppy_automation::{AutomationTask, CatchUpPolicy, ScheduleSpec, TurnOutcome};
use codepuppy_contracts::entities::{AutomationId, CanonicalDirectory, InstallScope, SessionId};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_desktop::bindings::dialog::{CANCEL_KEY, CONFIRM_KEY, NAME_KEY};
use codepuppy_desktop::bindings::gone::{GONE_KEY, HOME_KEY, NEW_KEY};
use codepuppy_desktop::bindings::palette::PALETTE;
use codepuppy_desktop::bindings::sidebar::{
    ARCHIVED_KEY, BACK_KEY, FILTER_KEY, NEW_CHAT_KEY, NEW_KEY as NEW_AUTOMATION_KEY, REREAD_KEY, RETRY_KEY, SEARCH_KEY,
    channel_key, chat_key, chat_part_key, package_key, project_key, project_part_key, task_key,
};
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::navigation::FIRST_PAGE;
use codepuppy_desktop::windows::WINDOW_SIZE;
use codepuppy_desktop::{
    DesktopHost, HostError, Place, Surface, UserFiles, WindowShell, headless_smoke, parse_arguments,
};
use codepuppy_ui::components::{guide_step_key, menu_item_key, palette_row_key};
use codepuppy_ui::frame::{
    ACCOUNT_KEY, BODY_KEY, NOTICE_CLOSE_KEY, NOTICES_KEY, RAIL_EDGE_KEY, RAIL_KEY, SIDEBAR_EDGE_KEY, SIDEBAR_KEY,
    TITLE_BAR_KEY, TITLE_KEY, TITLE_WITHIN_KEY,
};
use codepuppy_ui::host::{Env, Key, KeyEvent, Mods, Runtime};
use codepuppy_ui::{Command, Locale, Message};
use codepuppy_workspace::{ClearLevel, ClearPhase};
use entrypoints::*;
use feature_account::guide::{CANCEL, FAILED, GO_ON, GUIDE, SIGN_IN, SKIP};
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::{COMPOSER, GREETING, MODELS};
use feature_customization::{CustomizationChannel, ItemRef};
use feature_settings::SettingsSectionTab;
use feature_workspace::{FOLDER_INPUT_KEY, FeatureAction as WorkspaceAction};
use packages::{definition, install, pid};
use serde_json::json;
use support::*;

const END: Duration = Duration::from_secs(20);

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
    // The picture at the foot opens a menu over the page and leaves the page where it is.
    press(&mut rt, ACCOUNT_KEY);
    assert_eq!(title(&rt), "Settings › General");
    press(&mut rt, "account/menu-settings");
    assert!(element(&rt, "account/menu-settings").is_none(), "it closes with what was asked for");
}

/// Every section of the settings, the account and the models are entries of one sidebar. The page with the picker
/// of the models is not among them, and its command still leads there.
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
    let shown =
        |rt: &Runtime<WindowShell>| ["models/providers-add", "models/picker"].map(|key| element(rt, key).is_some());
    show_models(&mut rt);
    assert_eq!(shown(&rt), [false, true], "the page with the picker");
    press(&mut rt, Surface::Models.tab_key());
    assert_eq!(shown(&rt), [true, false], "its entry leads to the page of the settings");
    show_models(&mut rt);
    host.ingest_deep_link("codepuppy://settings?section=models").unwrap();
    refresh(&mut rt);
    refresh(&mut rt);
    assert_eq!(shown(&rt), [true, false], "and so does a link");
    go(&mut rt, Surface::Conversation);
    press(&mut rt, Surface::Settings.tab_key());
    assert!(host.shows(id_of(&rt), Surface::Settings));
}

/// The arrow over the sections leads to the page the window came from, however many pages of the settings were read
/// meanwhile. A window that began on one of those came from none, and goes to the chat.
#[test]
fn the_way_back_from_the_settings_leads_to_where_the_window_was() {
    let world = World::new("shell-settings-back");
    let host = world.start();
    let mut rt = window(&host, Surface::Settings, WINDOW_SIZE.0);
    press(&mut rt, BACK_KEY);
    assert!(host.shows(id_of(&rt), Surface::Conversation), "it came from no page");
    for before in [Surface::Automations, Surface::Customization, Surface::Conversation] {
        press(&mut rt, before.tab_key());
        for page in [Surface::Settings.tab_key(), Surface::Account.tab_key(), SettingsSectionTab::Memory.tab_key()] {
            press(&mut rt, page);
        }
        press(&mut rt, BACK_KEY);
        assert!(host.shows(id_of(&rt), before), "the way back leads to {before:?}");
    }
}

/// A caret and the lines around a field say that what is typed goes there. While another program has the keyboard it
/// does not: neither in a window that opened behind that one, nor after the user went there.
#[test]
fn a_field_looks_ready_to_be_typed_in_only_while_its_window_has_the_keyboard() {
    let world = World::new("shell-keyboard");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    press(&mut rt, Surface::Workspace.tab_key());
    rail::of_folder(&mut rt, Message::WorkspaceSwitchFolder);
    press(&mut rt, feature_workspace::FOLDER_INPUT_KEY);
    assert_eq!(focused(&rt).as_deref(), Some(feature_workspace::FOLDER_INPUT_KEY));
    rt.pointer_move(0.0, 0.0);
    let drawn = |rt: &mut Runtime<WindowShell>| {
        refresh(rt);
        rt.instances().len()
    };
    let behind = drawn(&mut rt);
    rt.window_focus(true);
    assert_eq!(drawn(&mut rt), behind + 3, "a caret and two lines");
    rt.window_focus(false);
    assert_eq!(drawn(&mut rt), behind);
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
    rail::of_folder(&mut rt, Message::WorkspaceSwitchFolder);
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

/// An install fails without a network; the window is back at the chat then.
fn a_press_fails(world: &World, rt: &mut Runtime<WindowShell>) {
    world.platform.state().offline = true;
    press(rt, Surface::Customization.tab_key());
    show_catalog(rt);
    let install = install_key(rt, "Audio and video");
    scroll_to(rt, &install);
    press(rt, &install);
    press(rt, Surface::Conversation.tab_key());
    assert!(element(rt, NOTICES_KEY).is_some(), "it says so in the corner");
}

/// What can have the focus is read by its name, in the language of the window it is in.
#[test]
fn what_takes_the_focus_is_named_in_the_language_of_its_window() {
    let world = World::new("shell-names");
    let host = world.start();
    let zh = ["左栏", "调整左栏宽度", "右栏", "调整右栏宽度", "账户与偏好"];
    let en = [
        "Left sidebar",
        "Resize the left sidebar",
        "Right sidebar",
        "Resize the right sidebar",
        "Account and preferences",
    ];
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
        ("no room for the sidebar", SIDEBAR_EDGE_KEY, |rt| widen(rt, 700.0)),
        // The next window has it closed too.
        ("the sidebar closed from its edge", SIDEBAR_EDGE_KEY, |rt| key(rt, Key::Command('b'), Mods::CMD)),
    ];
    let mut lost = Vec::new();
    for (how, held, leave) in cases {
        let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
        if how.contains("notice") || how.starts_with("Escape") || how.contains("space bar") {
            a_press_fails(&world, &mut rt);
        } else {
            press(&mut rt, Surface::Workspace.tab_key());
            rail::of_folder(&mut rt, Message::WorkspaceSwitchFolder);
        }
        // What was typed in the last window and not sent is there again.
        let written = value(&rt, COMPOSER) + "ab";
        fill(&mut rt, COMPOSER, "a");
        tab_to(&mut rt, held);
        leave(&mut rt);
        type_text(&mut rt, "b");
        let gone = held == COMPOSER || element(&rt, held).is_none();
        if !gone || element(&rt, NOTICES_KEY).is_some() || value(&rt, COMPOSER) != written {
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
    rail::of_folder(&mut rt, Message::WorkspaceSwitchFolder);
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

fn found_row(index: usize) -> String {
    palette_row_key(PALETTE, index)
}

/// Opens the search and types `text` in it.
fn search(rt: &mut Runtime<WindowShell>, text: &str) {
    key(rt, Key::Command('k'), Mods::CMD);
    assert_eq!(focused(rt).as_deref(), Some(PALETTE), "what is typed next is searched for");
    type_text(rt, text);
}

/// The names of what the search shows.
fn found(rt: &Runtime<WindowShell>) -> Vec<String> {
    (0..30).map_while(|index| label_of(rt, &found_row(index))).collect()
}

/// The search is one shortcut away on every page and finds the chats of all projects, the settings, what is
/// installed and the commands. Return opens the entry that fits best.
#[test]
fn the_search_goes_anywhere_from_every_page() {
    let (world, (_, notes), _roots) = world_with_projects("shell-search", 7);
    let host = world.start();
    let mut rt = window(&host, Surface::Automations, WINDOW_SIZE.0);
    search(&mut rt, "minutes");
    // The chats may become known while it is open.
    until(&mut rt, "the chats", |rt| !found(rt).is_empty());
    assert!(found(&rt)[0].starts_with("Minutes of Monday, ") && found(&rt)[0].contains("notes"), "{:?}", found(&rt));
    key(&mut rt, Key::Enter, Mods::NONE);
    until(&mut rt, "the chat", |rt| shows(rt, "About Minutes of Monday"));
    assert_eq!(host.chat(id_of(&rt)).unwrap().directory, notes);
    assert_eq!((element(&rt, PALETTE).is_none(), focused(&rt).as_deref()), (true, Some(COMPOSER)));

    // At most six of one kind; the arrows go round, and the pointer chooses as well.
    search(&mut rt, "shop");
    let chats = found(&rt).into_iter().filter(|name| name.starts_with("Shop ")).count();
    assert_eq!(chats, 6);
    let marked = |rt: &Runtime<WindowShell>| {
        (0..30).find(|index| a11y_node(rt, &found_row(*index)).and_then(|row| row.is_selected()) == Some(true))
    };
    let last = found(&rt).len() - 1;
    assert_eq!(marked(&rt), Some(0));
    key(&mut rt, Key::Up, Mods::NONE);
    assert_eq!(marked(&rt), Some(last));
    key(&mut rt, Key::Down, Mods::NONE);
    key(&mut rt, Key::Down, Mods::NONE);
    assert_eq!(marked(&rt), Some(1));
    type_text(&mut rt, " 0");
    assert_eq!(marked(&rt), Some(0), "another word, the first of its entries");
    key(&mut rt, Key::Escape, Mods::NONE);
    assert_eq!((element(&rt, PALETTE).is_none(), focused(&rt).as_deref()), (true, Some(COMPOSER)));

    for (words, page) in [("font size", Surface::Settings), ("go to customize", Surface::Customization)] {
        press(&mut rt, SEARCH_KEY);
        assert!(found(&rt).len() > 4, "something of each kind before a word is typed: {:?}", found(&rt));
        type_text(&mut rt, words);
        press(&mut rt, &found_row(0));
        assert!(host.shows(id_of(&rt), page), "{words}");
    }
    assert_eq!(host.settings_section(id_of(&rt)), Some(SettingsSectionTab::General));
    press(&mut rt, SEARCH_KEY);
    type_text(&mut rt, "new chat");
    let named = found(&rt);
    // The name of an entry is followed by where it leads.
    let at = |name: &str| named.iter().position(|row| row.split(", ").next() == Some(name)).expect(name);
    assert_ne!(at("New chat"), at("New chat shortcut"), "a shortcut is no command: {named:?}");
    press(&mut rt, &found_row(at("New chat shortcut")));
    assert_eq!(host.settings_section(id_of(&rt)), Some(SettingsSectionTab::Keybinds));
    world.nothing_left_this_computer();
}

/// Another window deletes a chat while the search is open here. A press and Return open what the row showed.
#[test]
fn a_row_of_the_search_opens_what_it_showed() {
    let (world, (shop, _), _roots) = world_with_projects("shell-search-shown", 4);
    let host = world.start();
    let mut there = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    until(&mut there, "the chats", |rt| element(rt, &chat("ses_shop3")).is_some());
    for with_return in [false, true] {
        let mut rt = window(&host, Surface::Automations, WINDOW_SIZE.0);
        search(&mut rt, "shop");
        until(&mut rt, "the chats", |rt| found(rt).iter().filter(|name| name.starts_with("Shop ")).count() > 2);
        if with_return {
            key(&mut rt, Key::Down, Mods::NONE);
        }
        refresh(&mut rt);
        let shown = |at: usize| format!("ses_shop{}", found(&rt)[at].as_bytes()[5] as char);
        let (gone, meant) = (shown(0), shown(1));
        choose(&mut there, &actions(&gone), "Delete");
        press(&mut there, CONFIRM_KEY);
        until(&mut there, "the end of the chat", |rt| element(rt, &chat(&gone)).is_none());
        // This window has drawn nothing since.
        if with_return {
            key(&mut rt, Key::Enter, Mods::NONE);
        } else {
            press(&mut rt, &found_row(1));
        }
        let chat = host.chat(id_of(&rt)).unwrap();
        assert_eq!(
            (chat.directory, chat.session),
            (shop.clone(), SessionId::new(&meant).ok()),
            "return: {with_return}"
        );
    }
}

/// A file of the folder opens beside the chat. When the folder cannot be searched, the search says so and asks
/// again.
#[test]
fn the_search_opens_a_file_beside_the_chat() {
    let world = World::new("shell-search-files");
    let folder = world.directory();
    std::fs::create_dir_all(format!("{}/docs", folder.as_str())).unwrap();
    std::fs::write(format!("{}/docs/week.md", folder.as_str()), "Everything of this week").unwrap();
    world.engine.state().files = vec![String::from("docs/week.md")];
    world.engine.state().unsearched = true;
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    ready_to_chat(&world, &mut rt, "sam");

    search(&mut rt, "week.m");
    until(&mut rt, "the failure", |rt| shows_words(rt, "Project files could not be searched"));
    world.engine.state().unsearched = false;
    press_only(&mut rt, &format!("{PALETTE}:retry"));
    until(&mut rt, "the file", |rt| element(rt, &found_row(0)).is_some());
    assert_eq!(found(&rt), ["week.md, docs, Opens beside the chat"]);
    // What was found stays until the next answer, and goes with the words.
    type_text(&mut rt, "d");
    until(&mut rt, "the next answer", |_| world.engine.asked("GET /api/fs/find") == 3);
    assert_eq!(found(&rt).len(), 1);
    key(&mut rt, Key::Enter, Mods::NONE);
    until(&mut rt, "the file beside the chat", |rt| shows_words(rt, "Everything of this week"));
    assert!(element(&rt, RAIL_KEY).is_some() && host.shows(id_of(&rt), Surface::Conversation));
}

/// Back and forward lead through the chats the window was in, whatever folder each is in. A chat that was
/// deleted meanwhile says so on its page, with a way on.
#[test]
fn back_and_forward_lead_through_the_chats_of_the_window() {
    let (world, (shop, notes), _roots) = world_with_projects("shell-trail", 2);
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    until(&mut rt, "the chats", |rt| element(rt, &chat("ses_shop0")).is_some());
    let start = world.directory();
    let is_in = |rt: &Runtime<WindowShell>, folder: &CanonicalDirectory, id: Option<&str>| {
        let shown = host.chat(id_of(rt)).unwrap();
        (&shown.directory, shown.session.as_ref().map(SessionId::as_str)) == (folder, id)
    };
    for (id, words) in [("ses_shop0", "About Shop 0"), ("ses_notes", "About Minutes of Monday")] {
        press(&mut rt, &chat(id));
        until(&mut rt, words, |rt| shows(rt, words));
    }
    let go = |rt: &mut Runtime<WindowShell>, command| {
        host.run_command(id_of(rt), command).unwrap();
        refresh(rt);
    };

    // They are commands of the search, on every page.
    press(&mut rt, Surface::Settings.tab_key());
    search(&mut rt, "back");
    let back = found(&rt).iter().position(|name| name == "Back").expect("the way back");
    press(&mut rt, &found_row(back));
    until(&mut rt, "the chat before", |rt| is_in(rt, &shop, Some("ses_shop0")));
    assert!(host.shows(id_of(&rt), Surface::Conversation));
    for _ in 0..2 {
        go(&mut rt, Command::GoBack);
        until(&mut rt, "where it began, and no further", |rt| is_in(rt, &start, None));
    }
    for (folder, id) in [(&shop, "ses_shop0"), (&notes, "ses_notes"), (&notes, "ses_notes")] {
        go(&mut rt, Command::GoForward);
        until(&mut rt, id, |rt| is_in(rt, folder, Some(id)));
    }

    // Another chat ends what was ahead.
    go(&mut rt, Command::GoBack);
    until(&mut rt, "the chat before", |rt| is_in(rt, &shop, Some("ses_shop0")));
    press(&mut rt, &chat("ses_shop1"));
    go(&mut rt, Command::GoForward);
    assert!(is_in(&rt, &shop, Some("ses_shop1")));
    go(&mut rt, Command::GoBack);
    assert!(is_in(&rt, &shop, Some("ses_shop0")));

    choose(&mut rt, &actions("ses_shop1"), "Delete");
    press(&mut rt, CONFIRM_KEY);
    go(&mut rt, Command::GoForward);
    until(&mut rt, "the page of a chat that is gone", |rt| element(rt, GONE_KEY).is_some());
    let has_keyboard = |rt: &Runtime<WindowShell>| focused(rt).as_deref() == Some(NEW_KEY);
    until(&mut rt, "what it offers has the keyboard", has_keyboard);
    let button = rt.elements().into_iter().find(|info| info.focused).unwrap();
    assert!(!button.focus_visible, "a page that is only looked at has no ring on it");
    assert!(shows_words(&rt, "This chat no longer exists") && !shows(&rt, "About Shop 1"));
    assert!(element(&rt, COMPOSER).is_none() && element(&rt, WINDOW_ERROR_KEY).is_none());
    assert!(element(&rt, &chat("ses_shop1")).is_none(), "going back to it does not list it again");
    assert_eq!(text_of(&rt, TITLE_KEY).as_deref(), Some(""), "there is nothing to name");
    press(&mut rt, HOME_KEY);
    assert!(element(&rt, GREETING).is_some() && element(&rt, GONE_KEY).is_none());
    go(&mut rt, Command::GoBack);
    until(&mut rt, "it is still gone", |rt| element(rt, GONE_KEY).is_some());
    until(&mut rt, "it has the keyboard again", has_keyboard);
    press(&mut rt, NEW_KEY);
    assert!(is_in(&rt, &shop, None) && element(&rt, GREETING).is_some());
    press(&mut rt, &chat("ses_shop0"));
    until(&mut rt, "a chat that is there", |rt| shows(rt, "About Shop 0"));
    world.nothing_left_this_computer();
}

/// A new chat and what it became are one place, and a chat that is deleted while it is shown is none.
#[test]
fn a_chat_that_begins_or_ends_is_no_step_of_the_way_back() {
    let world = World::new("shell-trail-new");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    ready_to_chat(&world, &mut rt, "sam");
    let session = |rt: &Runtime<WindowShell>| host.chat(id_of(rt)).unwrap().session;
    let go = |rt: &mut Runtime<WindowShell>, command| {
        host.run_command(id_of(rt), command).unwrap();
        refresh(rt);
    };
    let mut plans = Vec::new();
    for text in ["The first plan", "The second plan"] {
        go(&mut rt, Command::SessionNew);
        send(&world, &mut rt, text);
        plans.push(session(&rt).expect("it has begun"));
    }
    go(&mut rt, Command::GoBack);
    assert_eq!(session(&rt).as_ref(), Some(&plans[0]));
    go(&mut rt, Command::GoBack);
    assert_eq!(session(&rt).as_ref(), Some(&plans[0]), "the new chat it was is no place of its own");
    go(&mut rt, Command::GoForward);
    choose(&mut rt, &chat_part_key(&plans[1], "menu"), "Delete");
    press(&mut rt, CONFIRM_KEY);
    assert_eq!(session(&rt), None);
    go(&mut rt, Command::GoBack);
    assert_eq!(session(&rt).as_ref(), Some(&plans[0]), "the deleted one is not on the way");
}

/// What was read under one account is not drawn under the next one, and the way back begins where the window is.
/// The chats themselves are those of this computer: they stay in the list, and are read again.
#[test]
fn nothing_read_under_an_account_is_drawn_under_the_next() {
    let (world, (shop, _), _roots) = world_with_projects("shell-trail-account", 2);
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    go(&mut rt, Surface::Conversation);
    let is_in = |rt: &Runtime<WindowShell>, id: &str| {
        let shown = host.chat(id_of(rt)).unwrap();
        (&shown.directory, shown.session.as_ref().map(SessionId::as_str)) == (&shop, Some(id))
    };
    until(&mut rt, "the chats", |rt| element(rt, &chat("ses_shop0")).is_some());
    for (id, words) in [("ses_shop0", "About Shop 0"), ("ses_shop1", "About Shop 1")] {
        press(&mut rt, &chat(id));
        until(&mut rt, words, |rt| shows(rt, words));
    }

    // As long as the engine reads nothing out, there is nothing to draw.
    let said = |rt: &Runtime<WindowShell>| shows(rt, "About Shop 0") || shows(rt, "About Shop 1");
    world.engine.state().mute = true;
    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, OTHER_ACCOUNT, "acct_b");
    go(&mut rt, Surface::Conversation);
    assert!(is_in(&rt, "ses_shop1") && !said(&rt), "{:?}", drawn(&rt));
    host.run_command(id_of(&rt), Command::GoBack).unwrap();
    rt.frame(0.0);
    assert!(is_in(&rt, "ses_shop1") && !said(&rt), "the way back is the one of the account before");
    for id in ["ses_shop0", "ses_shop1"] {
        press(&mut rt, &chat(id));
        assert!(is_in(&rt, id) && !said(&rt), "{id}: {:?}", drawn(&rt));
    }

    // The chats are in the list as ever, and opening one reads it.
    world.engine.state().mute = false;
    for (id, words) in [("ses_shop1", "About Shop 1"), ("ses_shop0", "About Shop 0")] {
        press(&mut rt, &chat(id));
        until(&mut rt, words, |rt| shows(rt, words));
    }
    host.run_command(id_of(&rt), Command::GoBack).unwrap();
    refresh(&mut rt);
    assert!(is_in(&rt, "ses_shop1"), "a new way back began");
    world.nothing_left_this_computer();
}

/// The size goes in steps for every window and stays over a restart; the window goes full screen and comes back.
#[test]
fn every_window_is_drawn_larger_and_one_goes_full_screen() {
    let world = World::new("shell-zoom");
    let host = world.start();
    let two = |host: &DesktopHost| [Surface::Conversation, Surface::Settings].map(|page| window(host, page, 1200.0));
    let right = |rt: &mut Runtime<WindowShell>| {
        refresh(rt);
        edges(rt, BODY_KEY)[2] + 4.0
    };
    let mut windows = two(&host);
    let shift = Mods::CMD.union(Mods::SHIFT);
    for (pressed, mods, width) in [
        ('=', Mods::CMD, 1000.0),
        ('+', shift, 1200.0 / 1.4),
        ('-', Mods::CMD, 1000.0),
        ('0', Mods::CMD, 1200.0),
        ('-', Mods::CMD, 1500.0),
        ('0', Mods::CMD, 1200.0),
        ('=', Mods::CMD, 1000.0),
    ] {
        key(&mut windows[0], Key::Command(pressed), mods);
        let drawn = windows.each_mut().map(right);
        assert!(drawn.iter().all(|drawn| (drawn - width).abs() < 0.6), "{pressed}: {drawn:?} instead of {width}");
    }
    let asked = |rt: &mut Runtime<WindowShell>| rt.take_full_screen_request().map(|asked| format!("{asked:?}"));
    key(&mut windows[0], Key::Command('f'), Mods::CMD.union(Mods::CTRL));
    refresh(&mut windows[0]);
    assert_eq!(windows.each_mut().map(asked), [Some(String::from("Toggle")), None]);
    drop(windows);
    host.shutdown(END);
    drop(host);

    let host = world.start();
    let mut windows = two(&host);
    until(&mut windows[1], "the size it had", |rt| (edges(rt, BODY_KEY)[2] - 996.0).abs() < 0.6);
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
    let first = host.chat(id_of(&rt)).unwrap().session.unwrap();
    assert_eq!(title(&rt), "The first plan");
    assert!(element(&rt, TITLE_WITHIN_KEY).is_some(), "with the folder it is in");
    press(&mut rt, NEW_CHAT_KEY);
    assert_eq!(title(&rt), "Chat");
    assert!(element(&rt, TITLE_WITHIN_KEY).is_none());
    send(&world, &mut rt, "The second plan");

    let second = host.chat(id_of(&rt)).unwrap().session.unwrap();
    let entries = [&second, &first].map(chat_key);
    assert_eq!(entries.each_ref().map(|key| label_of(&rt, key).unwrap()), ["The second plan", "The first plan"]);
    assert!(edges(&rt, &entries[0])[1] < edges(&rt, &entries[1])[1], "the latest stands first");
    let marked = |rt: &Runtime<WindowShell>| entries.each_ref().map(|key| a11y_node(rt, key).unwrap().is_selected());
    assert_eq!(marked(&rt), [Some(true), Some(false)]);
    press(&mut rt, &entries[1]);
    assert_eq!(host.chat(id_of(&rt)).unwrap().session, Some(first));
    assert_eq!(title(&rt), "The first plan");
    world.nothing_left_this_computer();
}

/// Two projects beside the folder the window starts in, with chats of earlier runs; `chats` of them in the
/// first.
fn world_with_projects(name: &str, chats: usize) -> (World, (CanonicalDirectory, CanonicalDirectory), Vec<TempRoot>) {
    let world = World::new(name);
    let roots = ["shop", "notes"].map(|project| TempRoot::new(&format!("{name}-{project}"), BuildChannel::Dev));
    let folders = roots.each_ref().map(|root| {
        std::fs::create_dir_all(&root.path).unwrap();
        CanonicalDirectory::new(std::fs::canonicalize(&root.path).unwrap().to_str().unwrap()).unwrap()
    });
    for at in 0..chats {
        world.engine.keeps(&format!("ses_shop{at}"), folders[0].as_str(), &format!("Shop {at}"), 5 + at as u64);
    }
    world.engine.keeps("ses_notes", folders[1].as_str(), "Minutes of Monday", 90);
    let [shop, notes] = folders;
    (world, (shop, notes), roots.into())
}

fn chat(id: &str) -> String {
    chat_key(&SessionId::new(id).unwrap())
}

/// Presses the entry `words` of the menu behind the button `menu`.
fn choose(rt: &mut Runtime<WindowShell>, menu: &str, words: &str) {
    press(rt, menu);
    let entry = (0..8).map(|index| menu_item_key(menu, index));
    let entry = entry.into_iter().find(|entry| label_of(rt, entry).as_deref() == Some(words));
    let entry = entry.unwrap_or_else(|| panic!("{menu} offers no {words}: {:?}", drawn(rt)));
    press_only(rt, &entry);
    refresh(rt);
}

/// The button with what can be done with the chat `id`.
fn actions(id: &str) -> String {
    chat_part_key(&SessionId::new(id).unwrap(), "menu")
}

/// What stands in the row `key`.
fn row_says(rt: &Runtime<WindowShell>, key: &str, words: &str) -> bool {
    let [_, top, _, bottom] = edges(rt, key);
    rt.elements()
        .into_iter()
        .any(|info| info.text.as_deref() == Some(words) && info.rect[1] >= top && info.rect[1] + info.rect[3] <= bottom)
}

/// The chats of every project are there with the first frame's engine and nobody pressing anything, five of
/// each until the others are asked for. One of another project opens where it is, and what is folded or put
/// away stays so over a restart.
#[test]
fn the_sidebar_lists_the_chats_of_every_project() {
    let (world, (shop, notes), _roots) = world_with_projects("shell-projects", 7);
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    until(&mut rt, "the chats", |rt| element(rt, &chat("ses_shop0")).is_some());
    assert_eq!(label_of(&rt, &chat("ses_shop0")).as_deref(), Some("Shop 0"));
    assert!(row_says(&rt, &chat("ses_shop0"), "5 min"), "{:?}", drawn(&rt));
    assert!(element(&rt, &chat("ses_shop4")).is_some() && element(&rt, &chat("ses_shop5")).is_none());
    press(&mut rt, &project_part_key(&shop, "more"));
    assert!(element(&rt, &chat("ses_shop6")).is_some());

    press(&mut rt, &chat("ses_notes"));
    until(&mut rt, "the chat of the other project", |rt| shows(rt, "About Minutes of Monday"));
    let shown = host.chat(id_of(&rt)).unwrap();
    assert_eq!((shown.directory, title(&rt).as_str()), (notes.clone(), "Minutes of Monday"));
    let within = text_of(&rt, TITLE_WITHIN_KEY).unwrap();
    assert!(notes.as_str().ends_with(&format!("/{within}")), "{within}");
    assert_eq!(a11y_node(&rt, &chat("ses_notes")).unwrap().is_selected(), Some(true));
    // What works for the user writes in the projects they went to (`child-process-write-fence` BR-03).
    has_on_record(&world, &mut rt, &[notes.clone(), world.directory()]);

    // A new chat of a project is in its folder.
    choose(&mut rt, &project_part_key(&shop, "menu"), "New chat in this project");
    until(&mut rt, "the new chat", |rt| host.chat(id_of(rt)).is_some_and(|chat| chat.directory == shop));
    assert_eq!(host.chat(id_of(&rt)).unwrap().session, None);
    has_on_record(&world, &mut rt, &[shop.clone(), notes.clone(), world.directory()]);

    press(&mut rt, &project_key(&shop));
    assert!(element(&rt, &chat("ses_shop0")).is_none(), "it is folded");
    choose(&mut rt, &project_part_key(&notes, "menu"), "Archive project");
    assert!(element(&rt, &project_key(&notes)).is_none());
    tab_to(&mut rt, SIDEBAR_EDGE_KEY);
    key(&mut rt, Key::Right, Mods::NONE);
    let wide = edges(&rt, SIDEBAR_KEY)[2];
    assert!(wide > 48.0 + 248.0);
    drop(rt);
    host.shutdown(END);
    drop(host);

    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    until(&mut rt, "the projects", |rt| element(rt, &project_key(&shop)).is_some());
    assert_eq!(edges(&rt, SIDEBAR_KEY)[2], wide, "it is as wide as it was made");
    assert!(element(&rt, &chat("ses_shop0")).is_none(), "it is still folded");
    assert!(element(&rt, &project_key(&notes)).is_none(), "it is still put away");
    let name = notes.as_str().rsplit('/').next().unwrap();
    choose(&mut rt, ARCHIVED_KEY, &format!("Restore “{name}”"));
    assert!(element(&rt, &chat("ses_notes")).is_some());
    assert!(element(&rt, ARCHIVED_KEY).is_none(), "nothing is put away any more");
    world.nothing_left_this_computer();
}

/// An engine that does not come up, or does not say which chats there are, leaves a sidebar that says so; the
/// button in it asks again, and a new chat can be written meanwhile.
#[test]
fn chats_that_cannot_be_read_are_asked_for_again() {
    for is_broken in [true, false] {
        let (world, _, _roots) = world_with_projects("shell-unread", 1);
        {
            let mut state = world.engine.state();
            (state.broken, state.unlisted) = (is_broken, !is_broken);
        }
        let host = world.start();
        let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
        until(&mut rt, "the failure", |rt| element(rt, RETRY_KEY).is_some());
        assert!(shows_words(&rt, "Projects and chats could not be read"));
        fill(&mut rt, COMPOSER, "meanwhile");
        assert_eq!(value(&rt, COMPOSER), "meanwhile");
        {
            let mut state = world.engine.state();
            (state.broken, state.unlisted) = (false, false);
        }
        press_only(&mut rt, RETRY_KEY);
        until(&mut rt, "the chats", |rt| element(rt, &chat("ses_shop0")).is_some());
        assert!(element(&rt, RETRY_KEY).is_none());
    }
}

/// What another window does to a chat shows in a search that is open here.
#[test]
fn an_open_search_follows_what_becomes_of_the_chats() {
    let (world, _, _roots) = world_with_projects("shell-search-follows", 3);
    let host = world.start();
    let [mut here, mut there] = [(); 2].map(|()| window(&host, Surface::Conversation, WINDOW_SIZE.0));
    for rt in [&mut here, &mut there] {
        until(rt, "the chats", |rt| element(rt, &chat("ses_shop0")).is_some());
    }
    search(&mut here, "shop");
    let names = |rt: &Runtime<WindowShell>| {
        let first = |name: String| name.split(',').next().unwrap().to_owned();
        found(rt).into_iter().map(first).filter(|name| name.contains("Shop") || name.contains("Spring")).collect()
    };
    until(&mut here, "the answer", |_| {
        world.engine.asked("GET /api/fs/find") > 0 && host.pending_background_jobs() == 0
    });
    refresh(&mut here);
    let all: Vec<String> = names(&here);
    assert_eq!(all, ["Shop 0", "Shop 1", "Shop 2"]);
    key(&mut here, Key::Down, Mods::NONE);
    key(&mut here, Key::Down, Mods::NONE);

    choose(&mut there, &actions("ses_shop0"), "Delete");
    press(&mut there, CONFIRM_KEY);
    assert!(element(&there, &chat("ses_shop0")).is_none());
    here.frame(0.0);
    let left: Vec<String> = names(&here);
    assert_eq!(left, ["Shop 1", "Shop 2"], "the deleted one can still be chosen");
    // What was chosen meanwhile stays chosen.
    key(&mut here, Key::Enter, Mods::NONE);
    until(&mut here, "the chat that was chosen", |rt| shows(rt, "About Shop 2"));
}

/// The answer to a name that was given before ends nothing that was asked since.
#[test]
fn a_late_answer_leaves_the_next_name_alone() {
    for is_taken in [true, false] {
        let (world, _, _roots) = world_with_projects("shell-late-name", 1);
        let host = world.start();
        let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
        until(&mut rt, "the chats", |rt| element(rt, &chat("ses_shop0")).is_some());
        let gate = Arc::new(StepGate::default());
        world.engine.state().renames = Some(Arc::clone(&gate));
        world.engine.state().obstinate = !is_taken;
        let name = |rt: &Runtime<WindowShell>| element(rt, &format!("{NAME_KEY}:text")).and_then(|info| info.text);
        // Nothing here waits for what is on its way.
        let types = |rt: &mut Runtime<WindowShell>, text: &str| {
            rt.key(KeyEvent { key: Key::Text(text.to_owned()), mods: Mods::NONE });
            rt.frame(0.0);
        };
        let renames = |rt: &mut Runtime<WindowShell>| {
            press_only(rt, &actions("ses_shop0"));
            let entry = (0..8).map(|index| menu_item_key(&actions("ses_shop0"), index));
            let entry = entry.into_iter().find(|entry| label_of(rt, entry).as_deref() == Some("Rename")).unwrap();
            press_only(rt, &entry);
            assert_eq!(name(rt).as_deref(), Some("Shop 0"));
        };

        renames(&mut rt);
        types(&mut rt, " first");
        press_only(&mut rt, CONFIRM_KEY);
        gate.wait_entered(1);
        press_only(&mut rt, CANCEL_KEY);
        renames(&mut rt);
        types(&mut rt, " second");
        gate.open();
        refresh(&mut rt);
        assert_eq!(gate.overstayed(), 0);
        assert!(element(&rt, NAME_KEY).is_some(), "the answer to the first name closed the second dialog");
        assert_eq!(name(&rt).as_deref(), Some("Shop 0 second"));
        assert!(!shows_words(&rt, "The chat was not renamed. Try again."), "nobody was asked for that name yet");
        let named = if is_taken { "Shop 0 first" } else { "Shop 0" };
        assert_eq!(label_of(&rt, &chat("ses_shop0")).as_deref(), Some(named));

        world.engine.state().obstinate = false;
        press(&mut rt, CONFIRM_KEY);
        assert!(element(&rt, NAME_KEY).is_none());
        assert_eq!(label_of(&rt, &chat("ses_shop0")).as_deref(), Some("Shop 0 second"));
    }
}

/// What the search could not look through is said beside what it found, with the way to try again.
#[test]
fn a_search_that_found_something_still_says_what_it_could_not_look_through() {
    let (world, _, _roots) = world_with_projects("shell-search-part", 1);
    world.engine.state().files = vec![String::from("docs/shop.md")];
    world.engine.state().unsearched = true;
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    until(&mut rt, "the chats", |rt| element(rt, &chat("ses_shop0")).is_some());
    let failed = |rt: &Runtime<WindowShell>| shows_words(rt, "Project files could not be searched");
    search(&mut rt, "shop");
    until(&mut rt, "the failure beside the chat", failed);
    assert!(found(&rt)[0].starts_with("Shop 0, "), "{:?}", found(&rt));
    world.engine.state().unsearched = false;
    press_only(&mut rt, &format!("{PALETTE}:retry"));
    until(&mut rt, "the file", |rt| found(rt).iter().any(|name| name.starts_with("shop.md, ")));
    assert!(!failed(&rt) && element(&rt, &format!("{PALETTE}:retry")).is_none());
}

/// Whether anything drawn reads `words`.
fn shows_words(rt: &Runtime<WindowShell>, words: &str) -> bool {
    rt.elements().into_iter().any(|info| info.text.as_deref() == Some(words))
}

/// A chat gets another name, and is deleted once that was asked. What the engine does not do is said in the
/// dialog, which stays open for another try.
#[test]
fn a_chat_is_renamed_and_deleted_from_the_sidebar() {
    let (world, _, _roots) = world_with_projects("shell-chat-actions", 2);
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    until(&mut rt, "the chats", |rt| element(rt, &chat("ses_shop0")).is_some());

    choose(&mut rt, &actions("ses_shop0"), "Rename");
    assert_eq!(focused(&rt).as_deref(), Some(NAME_KEY), "the name can be typed at once");
    for _ in 0.."Shop 0".len() {
        key(&mut rt, Key::Backspace, Mods::NONE);
    }
    assert!(a11y_node(&rt, CONFIRM_KEY).unwrap().is_disabled(), "a chat has a name");
    ["Spring", " ", "sale"].into_iter().for_each(|letters| type_text(&mut rt, letters));
    world.engine.state().obstinate = true;
    key(&mut rt, Key::Enter, Mods::NONE);
    assert!(shows_words(&rt, "The chat was not renamed. Try again."));
    assert_eq!(label_of(&rt, &chat("ses_shop0")).as_deref(), Some("Shop 0"));
    world.engine.state().obstinate = false;
    press(&mut rt, CONFIRM_KEY);
    assert!(element(&rt, CONFIRM_KEY).is_none(), "it is done");
    assert_eq!(label_of(&rt, &chat("ses_shop0")).as_deref(), Some("Spring sale"));
    assert_eq!(world.engine.state().chats["ses_shop0"].title.as_deref(), Some("Spring sale"));

    choose(&mut rt, &actions("ses_shop0"), "Delete");
    assert!(shows_words(&rt, "“Spring sale” and all of its messages will be deleted."));
    press(&mut rt, CANCEL_KEY);
    assert!(element(&rt, &chat("ses_shop0")).is_some() && element(&rt, CONFIRM_KEY).is_none());
    choose(&mut rt, &actions("ses_shop0"), "Delete");
    key(&mut rt, Key::Escape, Mods::NONE);
    assert!(element(&rt, CONFIRM_KEY).is_none(), "Escape is no answer");
    assert!(world.engine.state().chats.contains_key("ses_shop0"));
    choose(&mut rt, &actions("ses_shop0"), "Delete");
    world.engine.state().obstinate = true;
    press(&mut rt, CONFIRM_KEY);
    assert!(shows_words(&rt, "The chat was not deleted. Try again."));
    world.engine.state().obstinate = false;
    press(&mut rt, CONFIRM_KEY);
    assert!(element(&rt, &chat("ses_shop0")).is_none() && element(&rt, CONFIRM_KEY).is_none());
    assert!(!world.engine.state().chats.contains_key("ses_shop0"));
    type_text(&mut rt, "next");
    assert_eq!(value(&rt, COMPOSER), "next", "what had the focus is gone with the chat");
    assert!(element(&rt, &chat("ses_shop1")).is_some());
}

/// The window whose chat is deleted goes on in a new one, with what was typed in one and not sent.
#[test]
fn the_window_of_a_deleted_chat_has_the_text_of_the_new_one() {
    let (world, _, _roots) = world_with_projects("shell-chat-left", 1);
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    until(&mut rt, "the chats", |rt| element(rt, &chat("ses_notes")).is_some());
    press(&mut rt, &chat("ses_notes"));
    until(&mut rt, "the chat of the other project", |rt| shows(rt, "About Minutes of Monday"));
    let mut other = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    fill(&mut other, COMPOSER, "a new idea");
    host.close_window(id_of(&other));
    assert_eq!(value(&rt, COMPOSER), "", "that is of the new chat");

    choose(&mut rt, &actions("ses_notes"), "Delete");
    press(&mut rt, CONFIRM_KEY);
    assert_eq!(host.chat(id_of(&rt)).unwrap().session, None);
    assert_eq!(value(&rt, COMPOSER), "a new idea");
}

/// What was said in a chat goes on the clipboard without opening it.
#[test]
fn a_chat_is_copied_from_the_sidebar() {
    let (world, _, _roots) = world_with_projects("shell-copy", 1);
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    until(&mut rt, "the chats", |rt| element(rt, &chat("ses_shop0")).is_some());
    choose(&mut rt, &actions("ses_shop0"), "Copy chat");
    let copied = rt.take_copy_request().expect("the text of the chat");
    assert_eq!(copied.content().text(), "## User\nShop 0\n\n## Assistant\nAbout Shop 0");
    assert!(!shows_words(&rt, "Chat copied"), "nobody knows yet");
    rt.complete_copy(copied.id().unwrap(), Ok(()));
    refresh(&mut rt);
    assert!(shows_words(&rt, "Chat copied"));
    world.clock.advance_millis(3_900);
    refresh(&mut rt);
    assert!(shows_words(&rt, "Chat copied"));
    world.clock.advance_millis(200);
    until(&mut rt, "the words leave by themselves", |rt| !shows_words(rt, "Chat copied"));

    world.engine.state().mute = true;
    choose(&mut rt, &actions("ses_shop0"), "Copy chat");
    until(&mut rt, "the refusal", |rt| shows_words(rt, "The chat could not be read"));
}

/// The application starts at home, with the program's own arguments and nothing else: the greeting over a
/// composer that takes the first message. It goes once something was said.
#[test]
fn the_first_page_is_home() {
    let world = World::new("shell-home");
    let root = world.root.path.to_str().unwrap();
    let options = parse_arguments(["--headless-smoke", "--data-root", root].map(String::from)).unwrap();
    assert_eq!(headless_smoke(&options).unwrap().surface, Surface::Conversation);

    let host = world.start();
    let mut rt = window(&host, FIRST_PAGE, WINDOW_SIZE.0);
    assert_eq!(label_of(&rt, GREETING).as_deref(), Some("What shall we work on?"));
    assert!(element(&rt, SIDEBAR_KEY).is_some());
    fill(&mut rt, COMPOSER, "typed at home");
    assert_eq!(value(&rt, COMPOSER), "typed at home");
    empty(&mut rt, COMPOSER);
    ready_to_chat(&world, &mut rt, "sam");
    fill(&mut rt, COMPOSER, "A first question");
    key(&mut rt, Key::Enter, Mods::CMD);
    until(&mut rt, "the turn", |_| world.engine.prompts_of("A first question") == 1);
    assert!(element(&rt, GREETING).is_none(), "something was said");
    type_text(&mut rt, "and one more");
    assert_eq!(value(&rt, COMPOSER), "and one more", "the page moved, and the keys still go to the field");
}

/// One press begins a new chat, from the chat and from every other page; the one before it is still there.
/// A window more is one key further.
#[test]
fn a_new_chat_is_one_shortcut_away_on_every_page() {
    let world = World::new("shell-shortcut");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    ready_to_chat(&world, &mut rt, "sam");
    let shift = Mods::CMD.union(Mods::SHIFT);
    for (text, page, pressed, mods) in
        [("The first plan", Surface::Conversation, 'n', Mods::CMD), ("The second plan", Surface::Settings, 's', shift)]
    {
        send(&world, &mut rt, text);
        let session = host.chat(id_of(&rt)).unwrap().session.unwrap();
        press(&mut rt, page.tab_key());
        key(&mut rt, Key::Command(pressed), mods);
        assert!(host.shows(id_of(&rt), Surface::Conversation), "from {page:?}");
        assert_eq!(host.chat(id_of(&rt)).unwrap().session, None);
        assert!(element(&rt, GREETING).is_some());
        assert_eq!(label_of(&rt, &chat_key(&session)).as_deref(), Some(text));
        assert_eq!(host.open_windows().len(), 1, "it is the same window");
    }
}

/// Waits until `folders` and no others are on record as the projects of the user, the one opened last first. They are
/// written a moment after the window shows one.
#[track_caller]
fn has_on_record(world: &World, rt: &mut Runtime<WindowShell>, folders: &[CanonicalDirectory]) {
    until(rt, &format!("{folders:?} on record"), |_| world.root.compose().projects.folders() == folders);
}

/// A project that was closed is open to no engine any more once the one that has it did its work. Until then it goes on,
/// and what is sent meanwhile waits for nothing. One that is open again needs no other engine.
#[test]
fn the_next_engine_does_without_a_project_that_was_closed() {
    let (world, (shop, notes), _roots) = world_with_projects("shell-closed-project", 1);
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    ready_to_chat(&world, &mut rt, "sam");
    let goes_to = |rt: &mut Runtime<WindowShell>, id: &str, folder: &CanonicalDirectory| {
        press(rt, &chat(id));
        until(rt, id, |rt| host_of(rt).chat(id_of(rt)).is_some_and(|shown| shown.directory == *folder));
    };
    let says = |rt: &mut Runtime<WindowShell>, text: &str| {
        fill(rt, COMPOSER, text);
        press(rt, "conversation/send");
        until(rt, text, |_| world.engine.prompts_of(text) == 1);
        world.engine.state().starts.len()
    };
    let close = |rt: &Runtime<WindowShell>| {
        host_of(rt).workspace_action(id_of(rt), WorkspaceAction::CloseWorkspace).unwrap();
    };
    goes_to(&mut rt, "ses_shop0", &shop);
    let on_record = |rt: &mut Runtime<WindowShell>, is_there: bool| {
        until(rt, "the record", |_| world.root.compose().projects.folders().contains(&notes) == is_there);
    };
    let first = says(&mut rt, "what is in the shop");

    let mut beside = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    goes_to(&mut beside, "ses_notes", &notes);
    on_record(&mut beside, true);
    close(&beside);
    on_record(&mut beside, false);
    goes_to(&mut beside, "ses_shop0", &shop);
    press(&mut beside, NEW_CHAT_KEY);
    assert_eq!(says(&mut beside, "while the shop is at work"), first, "it is not held up");
    let begun = host.chat(id_of(&beside)).unwrap().session.unwrap();
    for session in ["ses_shop0", begun.as_str()] {
        world.engine.end_turn(session);
    }
    until(&mut beside, "the end of the turns", |rt| element(rt, "conversation/stop").is_none());
    until(&mut rt, "the end of the turns", |rt| element(rt, "conversation/stop").is_none());
    assert_eq!(says(&mut rt, "and after that"), first + 1, "this one never had the notes open");
    world.engine.end_turn("ses_shop0");
    until(&mut rt, "the end of the turn", |rt| element(rt, "conversation/stop").is_none());

    goes_to(&mut beside, "ses_notes", &notes);
    close(&beside);
    on_record(&mut beside, false);
    goes_to(&mut beside, "ses_notes", &notes);
    on_record(&mut beside, true);
    assert_eq!(says(&mut rt, "once it is open again"), first + 1);
}

/// The folder for whoever is in no project, which nobody made yet.
fn default_folder(home: &TempRoot) -> CanonicalDirectory {
    std::fs::create_dir_all(&home.path).unwrap();
    let place = std::fs::canonicalize(&home.path).unwrap().join("code-puppy");
    CanonicalDirectory::new(place.to_str().unwrap()).unwrap()
}

/// The application as it starts by itself: nobody named a folder, and `default` is the one for that.
fn start_by_itself(world: &World, default: &CanonicalDirectory) -> DesktopHost {
    let mut composed = world.compose();
    let default_folder = Some(default.as_str().into());
    composed.environment.user_files = UserFiles { system: None, default_folder };
    composed.desktop_host(world.config(None))
}

/// Nobody chooses a folder before their first message: a start, a new window and the new chat of the sidebar are
/// in the default one, which is made then, whatever project the user was in last. In a project ⌘N stays there.
#[test]
fn a_chat_needs_no_folder_to_be_chosen_first() {
    let (world, (shop, _), _roots) = world_with_projects("shell-default", 1);
    let home = TempRoot::new("shell-default-home", BuildChannel::Dev);
    let default = default_folder(&home);
    let host = start_by_itself(&world, &default);
    let is_in = |rt: &Runtime<WindowShell>, folder: &CanonicalDirectory, id: Option<&str>| {
        let shown = host_of(rt).chat(id_of(rt));
        shown.is_some_and(|shown| (&shown.directory, shown.session.as_ref().map(SessionId::as_str)) == (folder, id))
    };
    let mut rt = window(&host, FIRST_PAGE, WINDOW_SIZE.0);
    until(&mut rt, "the default folder", |rt| is_in(rt, &default, None));
    assert!(Path::new(default.as_str()).is_dir());
    assert!(element(&rt, GREETING).is_some() && element(&rt, WINDOW_ERROR_KEY).is_none());
    ready_to_chat(&world, &mut rt, "sam");
    let first = send(&world, &mut rt, "A first question");
    assert_eq!(world.engine.state().chats[&first].location["directory"], default.as_str());

    // What was begun in a project stays there.
    press(&mut rt, &chat("ses_shop0"));
    until(&mut rt, "the project", |rt| is_in(rt, &shop, Some("ses_shop0")));
    key(&mut rt, Key::Command('n'), Mods::CMD);
    assert!(is_in(&rt, &shop, None), "in a project a new chat is one of it");
    fill(&mut rt, COMPOSER, "for the shop");
    press(&mut rt, NEW_CHAT_KEY);
    until(&mut rt, "a chat of no project", |rt| is_in(rt, &default, None));
    assert_eq!(value(&rt, COMPOSER), "");
    host.run_command(id_of(&rt), Command::GoBack).unwrap();
    until(&mut rt, "the project again", |rt| is_in(rt, &shop, None));
    assert_eq!(value(&rt, COMPOSER), "for the shop");

    // The page of a chat that is gone leads home, or to a new chat where that one was.
    let gone = format!("codepuppy://chat?directory={}&session=ses_none", shop.as_str().replace('/', "%2F"));
    for (way, folder) in [(HOME_KEY, &default), (NEW_KEY, &shop)] {
        host.ingest_deep_link(&gone).unwrap();
        until(&mut rt, "the page of a chat that is gone", |rt| element(rt, GONE_KEY).is_some());
        press(&mut rt, way);
        until(&mut rt, way, |rt| is_in(rt, folder, None) && element(rt, GREETING).is_some());
    }

    let mut beside = window(&host, FIRST_PAGE, WINDOW_SIZE.0);
    until(&mut beside, "the default folder", |rt| is_in(rt, &default, None));
    host.workspace_action(id_of(&rt), WorkspaceAction::CloseWorkspace).unwrap();
    until(&mut rt, "it is in no project", |rt| is_in(rt, &default, None));
    press(&mut rt, &chat("ses_shop0"));
    until(&mut rt, "the project", |rt| is_in(rt, &shop, Some("ses_shop0")));
    // The default folder is no project.
    has_on_record(&world, &mut rt, &[shop]);
    drop((beside, rt, host));
    let mut rt = window(&start_by_itself(&world, &default), FIRST_PAGE, WINDOW_SIZE.0);
    until(&mut rt, "the default folder", |rt| is_in(rt, &default, None));
    world.nothing_left_this_computer();
}

/// The application as somebody gets it: whoever is new here is led through the first steps.
fn start_for_somebody_new(world: &World, default: &CanonicalDirectory) -> DesktopHost {
    let mut composed = world.compose();
    let default_folder = Some(default.as_str().into());
    composed.environment.user_files = UserFiles { system: None, default_folder };
    composed.environment.system.welcomes = true;
    composed.desktop_host(world.config(None))
}

/// What the steps of the guide say; `None` while there is no guide.
fn guide_steps(rt: &Runtime<WindowShell>) -> Option<[String; 3]> {
    element(rt, GUIDE)?;
    Some([0, 1, 2].map(|index| label_of(rt, &guide_step_key(GUIDE, index)).unwrap()))
}

/// The guide of a first start leads through the browser to the list of the models. It is there at every start until
/// the user goes on, and then in no window any more.
#[test]
fn somebody_new_is_led_to_the_models_until_they_go_on() {
    let world = World::new("shell-guide");
    let home = TempRoot::new("shell-guide-home", BuildChannel::Dev);
    let default = default_folder(&home);
    let due = Some(["Sign in In progress", "Choose a model", "Open your first project"].map(String::from));
    let start = || {
        let host = start_for_somebody_new(&world, &default);
        let mut rt = window(&host, FIRST_PAGE, WINDOW_SIZE.0);
        until(&mut rt, "the guide", |rt| guide_steps(rt).is_some());
        (host, rt)
    };
    // Whoever closes the window without a word finds it again.
    drop(start().1);
    let (host, mut rt) = start();
    let mut beside = window(&host, FIRST_PAGE, WINDOW_SIZE.0);
    assert_eq!([guide_steps(&rt), guide_steps(&beside)], [due.clone(), due.clone()]);

    // What went wrong is said on the card, and not a second time behind it.
    world.browser.1.store(true, Ordering::SeqCst);
    press(&mut rt, SIGN_IN);
    until(&mut rt, "why no browser came", |rt| element(rt, FAILED).is_some());
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none() && guide_steps(&rt) == due);
    world.browser.1.store(false, Ordering::SeqCst);

    press(&mut rt, SIGN_IN);
    until(&mut rt, "the browser", |rt| element(rt, CANCEL).is_some());
    assert!(element(&rt, FAILED).is_none() && element(&rt, SKIP).is_some());
    press(&mut rt, CANCEL);
    until(&mut rt, "another way in", |rt| element(rt, SIGN_IN).is_some());
    sign_in(&world, &mut rt, SIGN_IN, "sam");
    until(&mut rt, "the next step", |rt| guide_steps(rt).is_some_and(|steps| steps[0] == "Sign in Done"));
    assert_eq!(guide_steps(&rt).unwrap()[1], "Choose a model In progress");

    press(&mut rt, GO_ON);
    until(&mut rt, "the models to choose from", |rt| element(rt, MODELS).is_some());
    refresh(&mut beside);
    assert_eq!([guide_steps(&rt), guide_steps(&beside)], [None, None]);
    assert!(element(&beside, MODELS).is_none(), "the list is open where it was asked for");
    drop((beside, rt, host));

    let host = start_for_somebody_new(&world, &default);
    let mut rt = window(&host, FIRST_PAGE, WINDOW_SIZE.0);
    (0..3).for_each(|_| refresh(&mut rt));
    assert_eq!(guide_steps(&rt), None, "once is enough");
    world.nothing_left_this_computer();
}

/// Whoever finds the way alone leaves it with the last button or with Escape, and gets to the first page.
#[test]
fn whoever_skips_the_guide_is_at_home() {
    for way in [None, Some(SKIP)] {
        let world = World::new("shell-guide-left");
        let home = TempRoot::new("shell-guide-left-home", BuildChannel::Dev);
        let default = default_folder(&home);
        let host = start_for_somebody_new(&world, &default);
        let mut rt = window(&host, FIRST_PAGE, WINDOW_SIZE.0);
        until(&mut rt, "the guide", |rt| guide_steps(rt).is_some());
        // The keyboard is on none of its buttons, and what is typed goes nowhere behind it.
        key(&mut rt, Key::Enter, Mods::NONE);
        type_text(&mut rt, "typed too early");
        assert!(guide_steps(&rt).is_some() && world.browser.opened().is_empty());
        assert_eq!(value(&rt, COMPOSER), "");
        match way {
            Some(button) => press(&mut rt, button),
            None => key(&mut rt, Key::Escape, Mods::NONE),
        }
        refresh(&mut rt);
        assert!(guide_steps(&rt).is_none() && element(&rt, MODELS).is_none() && element(&rt, GREETING).is_some());
        type_text(&mut rt, "the first question");
        assert_eq!(value(&rt, COMPOSER), "the first question", "the keyboard is in the message again: {way:?}");
        drop((rt, host));
        let host = start_for_somebody_new(&world, &default);
        let mut rt = window(&host, FIRST_PAGE, WINDOW_SIZE.0);
        (0..3).for_each(|_| refresh(&mut rt));
        assert_eq!(guide_steps(&rt), None, "{way:?}");
    }
}

/// Where the default folder cannot be made, the window says so and goes on in the project of the last run.
#[test]
fn a_start_without_the_default_folder_goes_on_in_the_last_project() {
    let world = World::new("shell-no-default");
    let home = TempRoot::new("shell-no-default-home", BuildChannel::Dev);
    let default = default_folder(&home);
    std::fs::write(default.as_str(), "a file").unwrap();
    drop(window(&world.start(), FIRST_PAGE, WINDOW_SIZE.0));

    let host = start_by_itself(&world, &default);
    let mut rt = window(&host, FIRST_PAGE, WINDOW_SIZE.0);
    until(&mut rt, "the last project", |rt| {
        host.chat(id_of(rt)).is_some_and(|chat| chat.directory == world.directory())
    });
    let told = Some(HostError::OperationRefused(Message::WorkspaceDefaultFolderFailed));
    assert_eq!(host.job_error(id_of(&rt)), told);
    fill(&mut rt, COMPOSER, "typed there");
    press(&mut rt, NEW_CHAT_KEY);
    refresh(&mut rt);
    assert_eq!(value(&rt, COMPOSER), "typed there", "it stays where it is");
    assert_eq!(std::fs::read_to_string(default.as_str()).unwrap(), "a file");
}

/// What the side bar of the center says of the installed packages, with how many there are.
const PACKAGES: &str = "app/packages:section";

/// Whether one text of the window has all of `words` in it.
fn says_somewhere(rt: &Runtime<WindowShell>, words: &[&str]) -> bool {
    let texts = rt.elements().into_iter().filter_map(|info| info.text);
    texts.into_iter().any(|text| words.iter().all(|words| text.contains(words)))
}

/// The parts of the center and every installed package, once and by its name, stand left of its page. A press shows
/// the package on the page that is open if that has it, or else on the one that has them all.
#[test]
fn the_sidebar_of_the_center_leads_to_its_parts_and_to_every_package() {
    let world = World::new("shell-center");
    let host = world.start();
    let mut rt = window(&host, Surface::Customization, WINDOW_SIZE.0);
    let id = id_of(&rt);
    let shown = |rt: &Runtime<WindowShell>| host_of(rt).customization_choice(id_of(rt)).unwrap();
    assert!(row_says(&rt, PACKAGES, "0"));
    for (id, name) in [("office", "Office files"), ("sound", "audio notes")] {
        let mut named = definition(id);
        named["presentation"]["locales"]["en"]["displayName"] = json!(name);
        host.install_package(&install(&named, false, false)).unwrap();
    }
    refresh(&mut rt);
    let package = |id: &str| ItemRef { id: pid(&format!("acme:{id}")), scope: InstallScope::Global };
    let (office, sound) = (package_key(&package("office")), package_key(&package("sound")));
    assert_eq!(
        [&sound, &office].map(|row| label_of(&rt, row)),
        ["audio notes", "Office files"].map(|n| Some(n.into()))
    );
    assert!(edges(&rt, &sound)[1] < edges(&rt, &office)[1], "they are in the order of their names");
    assert!(row_says(&rt, PACKAGES, "2"));

    assert_eq!(shown(&rt), (CustomizationChannel::Connectors, None));
    press(&mut rt, &office);
    assert_eq!(shown(&rt), (CustomizationChannel::Packages, Some(package("office"))), "it has no connector");
    let skills = channel_key(CustomizationChannel::Skills);
    press(&mut rt, skills);
    assert_eq!(a11y_node(&rt, skills).unwrap().is_selected(), Some(true));
    press(&mut rt, &sound);
    assert_eq!(shown(&rt), (CustomizationChannel::Skills, Some(package("sound"))), "the page of the skills has it");
    assert_eq!((host.job_error(id), host.open_windows().len()), (None, 1));
}

/// Packages that cannot be read are no empty list, and are read again when the user asks for it.
#[test]
fn packages_that_cannot_be_read_are_read_again() {
    let world = World::new("shell-center-unread");
    let ledger = world.root.path.join("state/packages.db");
    std::fs::create_dir_all(ledger.parent().unwrap()).unwrap();
    std::fs::write(&ledger, "no database at all").unwrap();
    let host = world.start();
    let mut rt = window(&host, Surface::Customization, WINDOW_SIZE.0);
    until(&mut rt, "the button that reads them again", |rt| element(rt, REREAD_KEY).is_some());
    press(&mut rt, REREAD_KEY);
    assert!(element(&rt, REREAD_KEY).is_some(), "they still cannot be read");
    std::fs::remove_file(&ledger).unwrap();
    press(&mut rt, REREAD_KEY);
    until(&mut rt, "the packages", |rt| element(rt, REREAD_KEY).is_none() && row_says(rt, PACKAGES, "0"));
}

/// The automations stand left of their page with what is next for each. A press shows one, the filter narrows the
/// list, and the button leads to the field a new one is written in. Those that failed last are counted on the
/// narrow bar.
#[test]
fn the_sidebar_lists_the_automations_with_what_is_next_for_each() {
    let root = TempRoot::new("shell-automations", BuildChannel::Dev);
    let composition = fixtures::sealed_composition(&root);
    let mut world = wave2::World::new(clock());
    let inbox = Arc::new(wave2::ModelInbox::default());
    world.inbox = Some(Arc::clone(&inbox));
    let host = wave2::start_host(&composition, fixtures::signed_out_config(), &world);
    let named = |id: &str| AutomationId::new(id).unwrap();
    for (id, name, every_minutes) in [("digest", "Hourly digest", 60), ("plan", "Weekly plan", 7 * 24 * 60)] {
        host.upsert_automation(AutomationTask {
            id: named(id),
            name: name.into(),
            prompt: name.into(),
            enabled: true,
            schedule: ScheduleSpec::Interval { every_minutes },
            catch_up: CatchUpPolicy::SkipMissed,
            anchor: world.clock.now_utc(),
            next_due: None,
        })
        .unwrap();
    }
    let mut rt = window(&host, Surface::Automations, WINDOW_SIZE.0);
    let (digest, plan) = (task_key(&named("digest")), task_key(&named("plan")));
    let is_shown = |rt: &Runtime<WindowShell>, row: &str| a11y_node(rt, row).unwrap().is_selected() == Some(true);
    assert!(row_says(&rt, &digest, "Hourly digest") && row_says(&rt, &plan, "Weekly plan"));
    assert!(is_shown(&rt, &digest), "the page shows the first one");
    press(&mut rt, &plan);
    assert_eq!(host.selected_automation(id_of(&rt)), Some(named("plan")));
    assert!(is_shown(&rt, &plan) && !is_shown(&rt, &digest));

    let place = |index: usize| format!("{FILTER_KEY}#{index}");
    press(&mut rt, &place(2));
    assert!(element(&rt, &digest).is_none() && element(&rt, &plan).is_none(), "the cloud starts none");
    press(&mut rt, &place(1));
    assert!(element(&rt, &digest).is_some() && element(&rt, &plan).is_some());
    press(&mut rt, NEW_AUTOMATION_KEY);
    until(&mut rt, "the field of a new one", |rt| {
        focused(rt).as_deref() == Some(feature_automation::TextInput::Sentence.key())
    });

    // It runs, and how long it does goes on by itself.
    world.clock.advance_millis(3_600_000);
    assert_eq!(host.tick_automations().unwrap(), 1);
    until(&mut rt, "the run", |rt| row_says(rt, &digest, "Running · 00:00"));
    world.clock.advance_millis(65_000);
    until(&mut rt, "the time it takes", |rt| row_says(rt, &digest, "Running · 01:05"));
    let mode = Surface::Automations.tab_key();
    assert_eq!(label_of(&rt, mode).as_deref(), Some("Automations"));
    let run = host.automation_snapshot().unwrap().runs[0].clone();
    inbox.finish(&run.staged, TurnOutcome::Failed);
    host.settle_automation(&run.run_id, TurnOutcome::Failed).unwrap();
    refresh(&mut rt);
    assert!(says_somewhere(&rt, &["Last run failed · "]), "{:?}", drawn(&rt));
    assert_eq!(label_of(&rt, mode).as_deref(), Some("Automations · Last run failed: 1"));
    host.automation_action(id_of(&rt), AutomationAction::SetEnabled { id: named("digest"), enabled: false }).unwrap();
    refresh(&mut rt);
    assert!(row_says(&rt, &digest, "Paused"));
    assert_eq!(label_of(&rt, mode).as_deref(), Some("Automations"), "one that is paused asks for nothing");
}

/// 「清除数据…」 of the menu asks what is to go, on whatever page the window is. Nothing goes before the user said yes
/// to that: Escape and 「取消」 leave everything as it is.
#[test]
fn a_clear_is_asked_about_before_anything_goes() {
    let world = World::new("shell-clear");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation, WINDOW_SIZE.0);
    let is_idle = || matches!(host.clear_phase(), ClearPhase::Idle);
    let (cancel, confirm) = ("app/clear-dialog:cancel", "app/clear-dialog:confirm");
    for (level, yes) in [(ClearLevel::Credentials, "Clear and sign out"), (ClearLevel::Data, "Delete permanently")] {
        ask_to_clear(&mut rt, level);
        assert_eq!(label_of(&rt, confirm).as_deref(), Some(yes));
        press(&mut rt, cancel);
        assert!(element(&rt, confirm).is_none() && is_idle(), "{level:?}");
        ask_to_clear(&mut rt, level);
        key(&mut rt, Key::Escape, Mods::NONE);
        until(&mut rt, "its end", |rt| element(rt, confirm).is_none());
        assert!(is_idle(), "{level:?}");
    }
    // The question what is to go can be left the same way.
    host.run_command(id_of(&rt), Command::ClearData).unwrap();
    until(&mut rt, "what is to go", |rt| element(rt, "app/clear-dialog:data").is_some());
    assert_eq!(label_of(&rt, "app/clear-dialog:credentials").as_deref(), Some("Credentials only"));
    press(&mut rt, cancel);
    assert!(element(&rt, "app/clear-dialog:data").is_none() && is_idle());

    // Where a part of it cannot be looked into for now, it says that everything goes, and no size.
    let part = world.root.path.join("closed");
    let allow = |mode| std::fs::set_permissions(&part, std::fs::Permissions::from_mode(mode)).unwrap();
    std::fs::create_dir_all(&part).unwrap();
    allow(0o000);
    ask_to_clear(&mut rt, ClearLevel::Data);
    host.flush_background();
    refresh(&mut rt);
    allow(0o700);
    assert!(says_somewhere(&rt, &["This deletes all data."]) && !says_somewhere(&rt, &["This deletes about "]));
    press(&mut rt, cancel);

    // What would go is counted meanwhile, and what stays is said with it.
    ask_to_clear(&mut rt, ClearLevel::Data);
    until(&mut rt, "how much it is", |rt| says_somewhere(rt, &["This deletes about ", "your project files"]));
    press_only(&mut rt, confirm);
    until(&mut rt, "the clear", |rt| matches!(host_of(rt).clear_phase(), ClearPhase::Completed { .. }));
    assert!(element(&rt, confirm).is_none());
}
