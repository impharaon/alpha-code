//! The frame in a headless window: where its places are, and what the user can do to it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rune::{Cx, ElementInfo, Env, Runtime};

use super::*;
use crate::components::{Avatar, Pressable};
use crate::render::{RenderContext, UiIntent, list_item_key, render_node};
use crate::theme::ThemeChoice;
use crate::widgets::action_button;
use crate::{ChoiceLabel, HeadButton, I18nCatalog, Locale, NavEntry, Node, nodes};

const WINDOW: (f32, f32) = (1280.0, 800.0);
const MODES: [(&str, &str, IconName); 4] = [
    ("nav/conversation", "Chat", IconName::Message),
    ("nav/customization", "Customize", IconName::Blocks),
    ("nav/automations", "Automations", IconName::Clock),
    ("nav/settings", "Settings", IconName::Settings),
];
/// How many rows each column has: more than a window is high.
const ROWS: usize = 60;

struct Window {
    mode: &'static str,
    font_size: u32,
    sidebar: Option<f32>,
    rail: Option<f32>,
    has_notice: bool,
    has_dialog: bool,
    intents: Vec<FrameIntent>,
    presses: Vec<UiIntent>,
}

impl Window {
    fn new() -> Window {
        Window {
            mode: "nav/conversation",
            font_size: 14,
            sidebar: Some(248.0),
            rail: None,
            has_notice: false,
            has_dialog: false,
            intents: Vec::new(),
            presses: Vec::new(),
        }
    }
}

fn view(window: &Window, _: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::resolve(ThemeChoice::Light, false, window.font_size);
    let rows = |place: &str| {
        let row = |row| action_button(&format!("{place}/row-{row}"), "row", true, false, &theme, |_: &mut Window| {});
        col().w_full().children((0..ROWS).map(row).collect::<Vec<_>>())
    };
    let modes = MODES.map(|(key, label, icon)| ModeButton {
        key,
        icon,
        label,
        shortcut: Some(String::from("⌘1")),
        count: usize::from(key == "nav/automations") * 3,
        is_selected: key == window.mode,
        is_last: key == "nav/settings",
    });
    let answer = action_button("dialog/yes", "Yes", true, true, &theme, |_: &mut Window| {});
    let picture = Avatar::new("account/picture", String::from("U"), String::from("user"));
    let picture = Pressable::new(ACCOUNT_KEY, String::from("user"), nodes![picture]).corner(8).padding([3; 4]).into();
    let catalog = I18nCatalog::new(Locale::EnUs);
    let context = RenderContext { catalog: &catalog, theme: &theme };
    let frame = WindowFrame {
        modes_label: "Modes",
        modes: &modes,
        account: Some(render_node(&picture, context, |_: &mut Window, _| {})),
        controls_end: 72.0,
        title: "A chat",
        tools: None,
        rail_toggle: Some(RailToggle { key: "nav/workspace", label: "Rail", is_open: window.rail.is_some() }),
        sidebar: window.sidebar.map(|width| (rows("sidebar"), width)),
        page: PageSlot { key: window.mode, body: rows("page"), is_subtle: false },
        rail: window.rail.map(|width| (rows("rail"), width)),
        notice: window.has_notice.then(|| (text("It failed").key("notice/text"), "Close")),
        dialog: window.has_dialog.then_some(answer),
    };
    window_frame(frame, &theme, |window: &mut Window, intent| {
        if let FrameIntent::Pressed(key) = intent
            && MODES.iter().any(|(mode, ..)| *mode == key)
        {
            window.mode = key;
        }
        window.intents.push(intent);
    })
}

fn runtime(window: Window) -> Runtime<Window> {
    let mut rt = Runtime::new(window, view, WINDOW, Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn shown(rt: &Runtime<Window>, key: &str) -> Option<ElementInfo> {
    rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key))
}

fn rect(rt: &Runtime<Window>, key: &str) -> [f32; 4] {
    shown(rt, key).unwrap_or_else(|| panic!("{key} not drawn")).rect
}

fn settle(rt: &mut Runtime<Window>) {
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

fn press(rt: &mut Runtime<Window>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn type_key(rt: &mut Runtime<Window>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::NONE });
    settle(rt);
}

fn focused(rt: &Runtime<Window>) -> Option<String> {
    rt.elements().into_iter().find(|info| info.focused).and_then(|info| info.key)
}

fn tab_to(rt: &mut Runtime<Window>, target: &str) {
    for _ in 0..200 {
        if focused(rt).as_deref() == Some(target) {
            return;
        }
        type_key(rt, Key::Tab);
    }
    panic!("{target} is not reachable with Tab");
}

/// The measures of the released client: the title bar, the narrow bar, the sidebar, the page and the rail.
#[test]
fn the_places_are_where_the_released_client_has_them() {
    let mut window = Window::new();
    window.rail = Some(400.0);
    let rt = runtime(window);
    let near = |found: [f32; 4], wanted: [f32; 4]| {
        assert!(found.iter().zip(wanted).all(|(a, b)| (a - b).abs() <= 1.0), "{found:?} is not {wanted:?}");
    };
    near(rect(&rt, TITLE_BAR_KEY), [0.0, 0.0, 1280.0, 44.0]);
    near(rect(&rt, SIDEBAR_KEY), [48.0, 44.0, 248.0, 752.0]);
    near(rect(&rt, BODY_KEY), [296.0, 44.0, 580.0, 752.0]);
    near(rect(&rt, RAIL_KEY), [876.0, 44.0, 400.0, 752.0]);
    let title = rect(&rt, TITLE_KEY);
    assert!((title[0] - 312.0).abs() <= 1.0, "the title stands above the page: {title:?}");
    let [x, y, width, height] = rect(&rt, "nav/conversation");
    assert_eq!((x, width, height), (7.0, 34.0, 34.0));
    assert!((y - 48.0).abs() <= 1.0);
    near(rect(&rt, "nav/settings"), [7.0, 718.0, 34.0, 34.0]);
    near(rect(&rt, ACCOUNT_KEY), [7.0, 756.0, 34.0, 34.0]);

    // Without a sidebar the title keeps clear of the buttons of the operating system.
    let mut folded = Window::new();
    folded.sidebar = None;
    let rt = runtime(folded);
    assert!(shown(&rt, SIDEBAR_KEY).is_none() && shown(&rt, RAIL_KEY).is_none());
    assert_eq!(rect(&rt, TITLE_KEY)[0], 80.0);
}

#[test]
fn the_page_and_the_columns_scroll_on_their_own_and_the_bars_stay() {
    let mut window = Window::new();
    window.rail = Some(400.0);
    let mut rt = runtime(window);
    let last = format!("row-{}", ROWS - 1);
    for (place, key) in [("page", BODY_KEY), ("sidebar", SIDEBAR_KEY), ("rail", RAIL_KEY)] {
        let [x, y, width, height] = rect(&rt, key);
        let row = format!("{place}/{last}");
        assert!(rect(&rt, &row)[1] > y + height, "{place} is taller than the window");
        rt.wheel(x + width / 2.0, y + height / 2.0, -10_000.0);
        settle(&mut rt);
        let [_, top, _, tall] = rect(&rt, &row);
        assert!(top >= y && top + tall <= y + height + 1.0, "the end of {place} can be reached");
    }
    assert_eq!(rect(&rt, "nav/conversation")[1], 48.0);
    // Another page starts at its own top.
    press(&mut rt, "nav/automations");
    assert_eq!(rt.state.mode, "nav/automations");
    assert!(rect(&rt, "page/row-0")[1] >= rect(&rt, BODY_KEY)[1]);
}

#[test]
fn every_mode_is_a_tab_stop_and_only_a_press_opens_one() {
    let mut rt = runtime(Window::new());
    assert_eq!(shown(&rt, NAV_KEY).unwrap().role, "navigation");
    for (mode, _, _) in MODES {
        let before = rt.state.mode;
        tab_to(&mut rt, mode);
        assert_eq!(rt.state.mode, before, "standing on a mode opens nothing");
        type_key(&mut rt, Key::Text(String::from(" ")));
        assert_eq!(rt.state.mode, mode);
    }
    type_key(&mut rt, Key::Tab);
    assert_eq!(focused(&rt).as_deref(), Some(ACCOUNT_KEY), "the account is below the last one");
}

#[test]
fn every_mode_and_the_page_keep_their_room_at_every_font_size() {
    for font_size in [8, 14, 28, 72] {
        let mut window = Window::new();
        window.font_size = font_size;
        let mut rt = runtime(window);
        for (key, label, _) in MODES {
            let [x, y, width, height] = rect(&rt, key);
            assert!(x >= 0.0 && y >= 44.0 && x + width <= 48.0 && y + height <= WINDOW.1, "{font_size}: {key}");
            assert_eq!(shown(&rt, key).unwrap().label.as_deref(), Some(label));
            press(&mut rt, key);
            assert_eq!(rt.state.mode, key, "{font_size}");
        }
        let [_, _, width, height] = rect(&rt, BODY_KEY);
        assert!(width >= 900.0 && height >= 700.0, "{font_size}: no room for the page: {width} {height}");
    }
}

#[test]
fn the_edges_of_the_columns_are_dragged_and_moved_with_the_arrow_keys() {
    let mut window = Window::new();
    window.rail = Some(400.0);
    let mut rt = runtime(window);
    for (key, column, dragged) in [(SIDEBAR_EDGE_KEY, Column::Sidebar, 288.0), (RAIL_EDGE_KEY, Column::Rail, 360.0)] {
        rt.state.intents.clear();
        let [x, _, width, _] = rect(&rt, key);
        let (x, y) = (x + width / 2.0, 400.0);
        rt.pointer_down(x, y);
        rt.pointer_move(x + 40.0, y);
        rt.pointer_up(x + 40.0, y);
        settle(&mut rt);
        assert_eq!(rt.state.intents.last(), Some(&FrameIntent::Resized(column, dragged)), "{key}");
    }
    tab_to(&mut rt, SIDEBAR_EDGE_KEY);
    type_key(&mut rt, Key::Right);
    assert_eq!(rt.state.intents.last(), Some(&FrameIntent::Resized(Column::Sidebar, 264.0)));
    tab_to(&mut rt, RAIL_EDGE_KEY);
    type_key(&mut rt, Key::Right);
    assert_eq!(rt.state.intents.last(), Some(&FrameIntent::Resized(Column::Rail, 384.0)));
}

#[test]
fn a_notice_stands_in_the_corner_until_it_is_closed_and_a_dialog_holds_the_window() {
    let mut window = Window::new();
    window.has_notice = true;
    let mut rt = runtime(window);
    let [x, y, width, height] = rect(&rt, NOTICES_KEY);
    assert_eq!((x + width, y + height), (WINDOW.0 - 24.0, WINDOW.1 - 24.0));
    assert!(shown(&rt, "notice/text").is_some());
    press(&mut rt, NOTICE_CLOSE_KEY);
    assert_eq!(rt.state.intents, [FrameIntent::NoticeClosed]);

    rt.state.has_dialog = true;
    rt.invalidate();
    settle(&mut rt);
    assert_eq!(shown(&rt, DIALOG_KEY).unwrap().role, "dialog");
    rt.state.intents.clear();
    // Nothing behind it takes a press; one there leaves the dialog, as Escape does.
    press(&mut rt, "nav/settings");
    assert_eq!((rt.state.mode, &rt.state.intents[..]), ("nav/conversation", &[FrameIntent::DialogLeft][..]));
    type_key(&mut rt, Key::Escape);
    assert_eq!(rt.state.intents.len(), 2);
}

/// A head and a list, as a sidebar has them.
fn sidebar_view(window: &Window, _: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::resolve(ThemeChoice::Light, false, window.font_size);
    let entry = |label: &str, is_selected| NavEntry {
        key: None,
        label: ChoiceLabel::Text(label.to_owned()),
        icon: Some(IconName::Folder),
        is_selected,
    };
    let new = HeadButton { key: "sidebar/new", icon: IconName::Plus, message: "conversation.new", command: "chat.new" };
    let head =
        Node::Head { key: "sidebar/head", title: ChoiceLabel::Text(String::from("Code Puppy")), buttons: vec![new] };
    let list = Node::NavList {
        key: "sidebar/chats",
        label_message: "nav.conversation",
        is_titled: true,
        entries: vec![entry("first", false), entry("second", true), entry("third", false)],
    };
    let node = Node::Column { key: "sidebar/body", children: vec![head, list] };
    node.validate().unwrap();
    let catalog = I18nCatalog::new(Locale::ZhCn);
    assert_eq!(catalog.missing_keys(&node), Vec::<&str>::new());
    render_node(&node, RenderContext { catalog: &catalog, theme: &theme }, |window: &mut Window, intent| {
        window.presses.push(intent);
    })
}

#[test]
fn the_entries_of_a_sidebar_are_tab_stops_and_say_which_was_pressed() {
    let mut rt = Runtime::new(Window::new(), sidebar_view, (248.0, 600.0), Env::new(false, 2.0));
    rt.frame(0.0);
    let list = shown(&rt, "sidebar/chats").unwrap();
    assert_eq!((list.role, list.label.as_deref()), ("list", Some("对话")));
    press(&mut rt, "sidebar/new");
    press(&mut rt, &list_item_key("sidebar/chats", 2));
    let pressed = [UiIntent::Command("chat.new"), UiIntent::Choose { listbox: "sidebar/chats", index: 2 }];
    assert_eq!(rt.state.presses, pressed);

    let mut rt = Runtime::new(Window::new(), sidebar_view, (248.0, 600.0), Env::new(false, 2.0));
    rt.frame(0.0);
    for index in [0, 1, 2] {
        tab_to(&mut rt, &list_item_key("sidebar/chats", index));
        type_key(&mut rt, Key::Enter);
        assert_eq!(rt.state.presses.pop(), Some(UiIntent::Choose { listbox: "sidebar/chats", index }));
    }
}
