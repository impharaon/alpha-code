//! The frame in a headless window: where its places are, and what the user can do to it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rune::{Cx, ElementInfo, Env, Runtime};

use super::*;
use crate::components::{Avatar, Pressable};
use crate::render::{RenderContext, render_node};
use crate::theme::ThemeChoice;
use crate::widgets::action_button;
use crate::{I18nCatalog, Locale, nodes};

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
    title: (Option<&'static str>, &'static str),
    has_status: bool,
    is_narrow: bool,
    font_size: u32,
    sidebar: Option<f32>,
    rail: Option<f32>,
    has_notice: bool,
    room: PageRoom,
    intents: Vec<FrameIntent>,
}

impl Window {
    fn new() -> Window {
        Window {
            mode: "nav/conversation",
            title: (None, "A chat"),
            has_status: false,
            is_narrow: false,
            font_size: 14,
            sidebar: Some(248.0),
            rail: None,
            has_notice: false,
            room: PageRoom::Column,
            intents: Vec::new(),
        }
    }
}

fn view(window: &Window, _: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::resolve(ThemeChoice::Light, false, window.font_size);
    let rows = |place: &str| {
        let row = |row| action_button(&format!("{place}/row-{row}"), "row", true, false, &theme, |_: &mut Window| {});
        col().w_full().children((0..ROWS).map(row).collect::<Vec<_>>())
    };
    // The sidebar and the rail fill their place and scroll by themselves, under what stays at their top.
    let filling = |place: &str| {
        col().key(format!("{place}/list")).w_full().h_full().scroll(ScrollSpec::default()).child(rows(place))
    };
    let modes = MODES.map(|(key, label, icon)| ModeButton {
        key,
        icon,
        label,
        shortcut: Some(String::from("⌘1")),
        attention: (key == "nav/automations").then(|| (3, String::from("3 failed"))),
        is_selected: key == window.mode,
        is_last: key == "nav/settings",
    });
    let column =
        |body, width, label, edge_label| ColumnSlot { body, width, most: 480.0, label, edge_label, focus_return: None };
    let picture = Avatar::new("account/picture", String::from("U"), String::from("user"));
    let picture = Pressable::new(ACCOUNT_KEY, String::from("user"), nodes![picture]).corner(8).padding([3; 4]).into();
    let catalog = I18nCatalog::new(Locale::EnUs);
    let context = RenderContext { catalog: &catalog, theme: &theme };
    let frame = WindowFrame {
        modes_label: "Modes",
        modes: &modes,
        account: Some(render_node(&picture, context, |_: &mut Window, _| {})),
        controls_end: 72.0,
        title_within: window.title.0,
        title: window.title.1,
        title_status: window.has_status.then(|| el().key(TITLE_STATUS_KEY).size(78.0, 24.0)),
        is_narrow: window.is_narrow,
        tools: None,
        rail_toggle: Some(RailToggle { key: "nav/workspace", label: "Rail", is_open: window.rail.is_some() }),
        // A sidebar scrolls by itself, between its head and its foot.
        sidebar: window.sidebar.map(|width| column(filling("sidebar"), width, "Left", "Resize left")),
        page: PageSlot { key: window.mode, body: rows("page"), is_subtle: false, room: window.room },
        rail: window.rail.map(|width| column(filling("rail"), width, "Right", "Resize right")),
        notice: window.has_notice.then(|| NoticeSlot {
            body: text("It failed").key("notice/text"),
            close_label: "Close",
            focus_return: None,
        }),
        over: Vec::new(),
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

/// What a button of the narrow bar is called stands right of it with its shortcut, as in the released client:
/// over the first one macOS has the buttons that close, minimise and zoom the window. The picture says nothing.
#[test]
fn what_a_button_of_the_narrow_bar_is_called_stands_right_of_it() {
    let mut rt = runtime(Window::new());
    for (key, name) in MODES.map(|(key, name, _)| (key, Some(name))).into_iter().chain([(ACCOUNT_KEY, None)]) {
        rt.pointer_move(900.0, 400.0);
        settle(&mut rt);
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_move(x, y);
        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
        let said = rt.help_tooltip();
        let Some(name) = name else {
            assert!(said.is_none(), "{key}: {said:?}");
            continue;
        };
        let (words, place) = said.unwrap_or_else(|| panic!("{key} is not named"));
        let failed = if key == "nav/automations" { " · 3 failed" } else { "" };
        let says = std::iter::once(format!("{name}{failed}")).chain(caps("⌘1"));
        assert_eq!(words, says.collect::<Vec<_>>().join(" "));
        let button = rect(&rt, key);
        assert!(place[0] >= button[0] + button[2], "{key}: {place:?} is not right of {button:?}");
    }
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

/// As measured in the released client: the folder of the chat, a line, its name and what it is at. What is too
/// long is cut off, and the status stays whole.
#[test]
fn the_title_says_what_a_chat_is_in_and_what_it_is_at() {
    let titled = |within, name, is_narrow| {
        let rt = runtime(Window { title: (Some(within), name), has_status: true, is_narrow, ..Window::new() });
        [TITLE_WITHIN_KEY, TITLE_KEY, TITLE_STATUS_KEY].map(|key| rect(&rt, key))
    };
    let [within, name, status] = titled("weekly-report", "看看周报文件夹", false);
    assert!((within[0] - 312.0).abs() <= 1.0 && (within[2] - 84.7).abs() <= 1.5, "{within:?}");
    assert!((name[0] - 412.7).abs() <= 1.5 && (name[2] - 91.0).abs() <= 1.5, "{name:?}");
    assert!((status[0] - 507.7).abs() <= 2.0 && (status[1] - 10.0).abs() <= 1.0, "{status:?}");
    let long = "一个名字特别长的文件夹里的一个名字特别长的对话".repeat(6);
    let long: &'static str = Box::leak(long.into_boxed_str());
    for (is_narrow, most) in [(false, 180.0), (true, 110.0)] {
        let [within, name, status] = titled(long, long, is_narrow);
        assert!((within[2] - most).abs() <= 1.0, "{within:?}");
        assert!(status[0] >= name[0] + name[2] && status[0] + status[2] <= WINDOW.0, "{name:?} {status:?}");
        assert_eq!(status[2], 78.0);
    }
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
            let asks_for_something = key == "nav/automations";
            let name = if asks_for_something { "Automations · 3 failed" } else { label };
            assert_eq!(shown(&rt, key).unwrap().label.as_deref(), Some(name));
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
fn a_notice_stands_in_the_corner_until_it_is_closed() {
    let mut window = Window::new();
    window.has_notice = true;
    let mut rt = runtime(window);
    let [x, y, width, height] = rect(&rt, NOTICES_KEY);
    assert_eq!((x + width, y + height), (WINDOW.0 - 24.0, WINDOW.1 - 24.0));
    assert!(shown(&rt, "notice/text").is_some());
    press(&mut rt, NOTICE_CLOSE_KEY);
    assert_eq!(rt.state.intents, [FrameIntent::NoticeClosed]);
}

/// A page stands within the margins of all pages; one that has the whole place begins where that does.
#[test]
fn a_page_has_the_margins_of_all_pages_or_its_own() {
    let first_row = |room| {
        let rt = runtime(Window { room, ..Window::new() });
        let ([left, top, ..], [x, y, ..]) = (rect(&rt, BODY_KEY), rect(&rt, "page/row-0"));
        (x - left, y - top)
    };
    assert_eq!([PageRoom::Width, PageRoom::Whole].map(first_row), [(0.0, 0.0); 2]);
    let (left, top) = first_row(PageRoom::Column);
    assert!(left >= 40.0 && top == 32.0, "{left} {top}");
}

#[test]
fn a_page_that_has_the_whole_place_is_not_scrolled() {
    for (room, is_scrolled) in [(PageRoom::Whole, false), (PageRoom::Width, true), (PageRoom::Column, true)] {
        let mut rt = runtime(Window { room, ..Window::new() });
        let first = rect(&rt, "page/row-0");
        rt.wheel(first[0] + 200.0, first[1] + 200.0, -300.0);
        settle(&mut rt);
        assert_eq!(rect(&rt, "page/row-0")[1] < 0.0, is_scrolled, "{room:?}");
    }
}
