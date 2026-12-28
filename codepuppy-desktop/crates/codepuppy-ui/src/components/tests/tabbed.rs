//! The tabs over a panel that fills its place, and the tabs of the terminals.

use super::*;
use crate::frame::viewport_key;

const HEIGHT: f32 = 852.0;

/// A page with tabs that is as high as the window.
fn page(is_scrolling: bool, shown: Vec<Node>) -> Vec<Node> {
    let resident = [Item::new(text("文件")).keyed("test/files"), Item::new(text("终端")).keyed("test/terminal")];
    let page = TabbedPage::new("test/rail", text("文件"), Tabs::new("test/tabs", text("右栏"), resident, 0));
    let page = if is_scrolling { page.scrolls() } else { page };
    nodes![Stack::column("test/height").grow().children(nodes![page.children(shown)])]
}

/// A window whose page is as high as it is.
fn high_window(nodes: Vec<Node>) -> Runtime<Window> {
    let page = Stack::column("test/page").gap(0).padding([24, 24, 24, 24]).grow().children(nodes).into();
    let window = Window { page, intents: Vec::new(), slots: NativeSlots::default() };
    let mut rt = Runtime::new(window, filling_view, WINDOW, Env::new(false, 2.0));
    settle(&mut rt);
    rt
}

fn filling_view(window: &Window, cx: &mut Cx<Window>) -> El {
    rune::col().w_full().h_full().child(view(window, cx))
}

#[test]
fn what_a_page_with_tabs_shows_has_the_height_under_them() {
    let rt = high_window(page(false, nodes![Node::NativeRegion { key: "test/place" }]));
    let (tabs, place) = (element(&rt, "test/tabs").rect, element(&rt, "test/place").rect);
    assert!(place[1] >= tabs[1] + tabs[3], "under the tabs");
    assert!((place[1] + place[3] - 24.0 - HEIGHT).abs() <= 1.0, "down to the end of the page: {place:?}");
    assert_eq!(read(&rt, &panel_key("test/rail")).role(), A11yRole::TabPanel);
    assert_eq!(read(&rt, &panel_key("test/rail")).label(), Some("文件"));
    assert!(shown(&rt, "test/files").is_some_and(|tab| tab.role == "tab"), "a tab keeps its key");
}

#[test]
fn the_tabs_stay_while_a_long_page_scrolls_under_them() {
    let lines = |key: &str| {
        let line = |at| Text::new(format!("{key}{at}"), text("一行")).into();
        Stack::column(key.to_owned()).children((0..200).map(line).collect())
    };
    let mut rt = high_window(page(true, nodes![lines("test/long")]));
    let tabs = element(&rt, "test/tabs").rect;
    let top = |rt: &Runtime<Window>| element(rt, "test/long0").rect[1];
    let before = top(&rt);
    rt.pointer_move(400.0, 500.0);
    rt.wheel_event(rune::WheelEvent::new(0.0, -300.0).at(400.0, 500.0));
    settle(&mut rt);
    assert!(top(&rt) < before - 100.0, "the page moved: {before} {}", top(&rt));
    assert_eq!(element(&rt, "test/tabs").rect, tabs, "the tabs did not");
    assert!(shown(&rt, &viewport_key("test/rail", "test/long")).is_some());
}

const TERMINALS: &str = "test/terminals";

fn terminals(count: usize, chosen: usize) -> Vec<Node> {
    let one =
        |index: usize| Item::new(format!("终端 {}", index + 1)).running(index == 0).closes(("test/closes", index));
    let add = IconButton::new("test/add", IconName::Plus, text("新建终端")).press("sample.go");
    if count == 0 {
        return nodes![Button::new("test/new", text("新建终端")).press("sample.go")];
    }
    let tabs = TerminalTabs::new(TERMINALS, text("终端页签"), (0..count).map(one), chosen, add);
    nodes![tabs.leaves_to("test/new")]
}

#[test]
fn a_terminal_is_chosen_closed_and_opened_from_its_tabs() {
    let mut rt = window(terminals(3, 0));
    let tab = |index| format!("{TERMINALS}#{index}");
    assert_eq!(stops(&mut rt), [tab(0), text("test/add")], "the tabs are one stop, their buttons none");
    press_at(&mut rt, &tab(1));
    assert_eq!(sent(&mut rt), [choose(TERMINALS, 1)]);
    press_at(&mut rt, "test/add");
    assert_eq!(sent(&mut rt), [GO]);
    // The button of a tab nobody is on is there under the pointer.
    press_at(&mut rt, &close_key(TERMINALS, 2));
    assert_eq!(sent(&mut rt), [choose("test/closes", 2)]);
    assert_eq!(read(&rt, &close_key(TERMINALS, 2)).label(), Some("关闭 终端 3"));
}

#[test]
fn a_tab_closed_from_the_keyboard_leaves_it_on_the_next_one() {
    let mut rt = window(terminals(3, 1));
    let tab = |index| format!("{TERMINALS}#{index}");
    focus(&mut rt, &tab(1));
    press_key(&mut rt, Key::Delete);
    assert_eq!(sent(&mut rt), [choose("test/closes", 1)]);
    show(&mut rt, terminals(2, 1));
    assert_eq!(focused(&rt), Some(tab(1)), "the one after it stands there now");
    press_key(&mut rt, Key::Backspace);
    show(&mut rt, terminals(1, 0));
    assert_eq!(focused(&rt), Some(tab(0)), "after the last one the one before");
    press_key(&mut rt, Key::Delete);
    show(&mut rt, terminals(0, 0));
    assert_eq!(focused(&rt).as_deref(), Some("test/new"), "and without any the button that opens one");
    // A shortcut that has another key held is none of the tab.
    show(&mut rt, terminals(1, 0));
    focus(&mut rt, &tab(0));
    sent(&mut rt);
    rt.key(KeyEvent { key: Key::Backspace, mods: Mods { cmd: true, ..Mods::NONE } });
    assert_eq!(sent(&mut rt), []);
}

#[test]
fn many_terminals_scroll_and_leave_the_button_in_sight() {
    let rt = window(terminals(14, 0));
    let button = element(&rt, "test/add").rect;
    assert!(button[0] + button[2] <= WINDOW.0 - 23.0, "{button:?}");
}
