//! The sidebar in a headless window: what can be pressed in it, and what stays while its list scrolls.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rune::{Cx, ElementInfo, Env, Key, KeyEvent, Mods, Runtime};

use super::*;
use crate::components::{IconButton, Menu, MenuItem, menu_item_key, overlay_layer, popup_key};
use crate::theme::ThemeChoice;
use crate::{DesktopTheme, I18nCatalog, Locale, NativeSlots};

const SIZE: (f32, f32) = (248.0, 600.0);

struct Shown {
    sidebar: ContextualSidebar,
    presses: Vec<UiIntent>,
    slots: NativeSlots,
}

const fn to(index: usize) -> UiIntent {
    UiIntent::Choose { listbox: "app/side", index }
}

fn words(text: &str) -> ChoiceLabel {
    ChoiceLabel::Text(text.to_owned())
}

fn view(shown: &Shown, _: &mut Cx<Shown>) -> El {
    let theme = DesktopTheme::resolve(ThemeChoice::Light, false, 14);
    let node = Node::Sidebar(Box::new(shown.sidebar.clone()));
    node.validate().unwrap();
    let catalog = I18nCatalog::new(Locale::ZhCn);
    assert_eq!(catalog.missing_keys(&node), Vec::<&str>::new());
    let context = RenderContext { catalog: &catalog, theme: &theme };
    let parts = WindowParts { selected: None, slots: Some(&shown.slots) };
    let send = |shown: &mut Shown, intent| shown.presses.push(intent);
    let sidebar = crate::render::render_node_in(&node, context, parts, send);
    el().w_full().h_full().child(sidebar).child(overlay_layer())
}

fn draw_it(sidebar: ContextualSidebar) -> Runtime<Shown> {
    let mut rt = Runtime::new(
        Shown { sidebar, presses: Vec::new(), slots: NativeSlots::default() },
        view,
        SIZE,
        Env::new(false, 2.0),
    );
    rt.frame(0.0);
    rt
}

fn info(rt: &Runtime<Shown>, key: &str) -> ElementInfo {
    let found = rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("{key} is not drawn"))
}

fn settle(rt: &mut Runtime<Shown>) {
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

fn press(rt: &mut Runtime<Shown>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn type_key(rt: &mut Runtime<Shown>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::NONE });
    settle(rt);
}

/// The projects of the user with their chats: two of the first are shown, the second is folded.
fn projects() -> ContextualSidebar {
    let chat = |key: &str, index| SideRow { level: SideLevel::Nested, ..SideRow::new(key, words(key), to(index)) };
    let menu = Menu::new(IconButton::new("ses_1/menu", IconName::More, words("actions")).sm())
        .item(MenuItem::new(words("rename")).press(to(3)));
    let first = SideRow { menu: Some(menu.into()), end: vec![SideMark::Words(words("3 小时"))], ..chat("ses_1", 2) };
    let more = SideRow { level: SideLevel::More, ..SideRow::new("more", words("more"), to(5)) };
    let project = |key: &str, is_folded, press, parts| SideSection {
        fold: Some((is_folded, to(press))),
        ..SideSection::new(key, words(key), parts)
    };
    let open = vec![SidePart::Row(first), SidePart::Row(chat("ses_2", 4).selected(true)), SidePart::Row(more)];
    ContextualSidebar {
        buttons: vec![SideButton::new("new", IconName::Plus, words("new"), UiIntent::Command("chat.new"))],
        search: Some(SideSearch { key: "search", label: words("search"), keys: String::from("⌘ K"), press: to(0) }),
        parts: vec![
            SidePart::Section(project("open", false, 1, open)),
            SidePart::Section(project("folded", true, 6, vec![SidePart::Row(chat("ses_3", 7))])),
        ],
        foot: vec![SidePart::Row(SideRow::new("archived", words("archived"), to(8)))],
        ..ContextualSidebar::new("app/side", words("Code Puppy"))
    }
}

#[test]
fn everything_in_a_sidebar_can_be_pressed_with_the_pointer_and_with_the_keyboard() {
    let entry = menu_item_key("ses_1/menu", 0);
    let expected = [
        ("new", UiIntent::Command("chat.new")),
        ("search", to(0)),
        ("open", to(1)),
        ("ses_1", to(2)),
        ("ses_1/menu", to(3)),
        ("ses_2", to(4)),
        ("more", to(5)),
        ("folded", to(6)),
        ("archived", to(8)),
    ];
    let mut rt = draw_it(projects());
    for (key, intent) in expected {
        press(&mut rt, key);
        if key == "ses_1/menu" {
            press(&mut rt, &entry);
        }
        assert_eq!(rt.state.presses.pop(), Some(intent), "{key}");
    }
    let mut rt = draw_it(projects());
    for (key, intent) in expected {
        type_key(&mut rt, Key::Tab);
        assert!(info(&rt, key).focused, "Tab goes to {key} next");
        type_key(&mut rt, Key::Enter);
        if key == "ses_1/menu" {
            assert!(info(&rt, &entry).focused, "the first entry can be taken at once");
            type_key(&mut rt, Key::Enter);
            assert!(info(&rt, key).focused, "the keyboard is where it was");
        }
        assert_eq!(rt.state.presses.pop(), Some(intent), "{key}");
    }
    assert!(!rt.elements().iter().any(|info| info.key.as_deref() == Some("ses_3")), "its project is folded");
}

#[test]
fn the_arrow_keys_go_through_the_list_as_well() {
    let row = |index| SidePart::Row(SideRow::new(format!("row-{index}"), words("row"), to(index)).selected(index == 1));
    let parts = (0..3).map(row).collect();
    let mut rt = draw_it(ContextualSidebar { parts, ..ContextualSidebar::new("app/side", words("Settings")) });
    type_key(&mut rt, Key::Tab);
    assert!(info(&rt, "row-0").focused);
    type_key(&mut rt, Key::Down);
    type_key(&mut rt, Key::Down);
    type_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.presses, [to(2)]);
}

#[test]
fn only_the_list_scrolls() {
    let row = |index| SidePart::Row(SideRow::new(format!("row-{index}"), words("row"), to(index)));
    let mut rt = draw_it(ContextualSidebar { parts: (0..100).map(row).collect(), ..projects() });
    let at = |rt: &Runtime<Shown>, key: &str| info(rt, key).rect[1];
    let still = ["new", "search", "archived"].map(|key| (key, at(&rt, key)));
    assert!(still[2].1 < SIZE.1, "the foot is there: {still:?}");
    let first = at(&rt, "row-0");
    rt.wheel(100.0, 300.0, -200.0);
    settle(&mut rt);
    assert_eq!(at(&rt, "row-0"), first - 200.0);
    assert_eq!(["new", "search", "archived"].map(|key| (key, at(&rt, key))), still);
}

#[test]
fn the_menu_of_a_row_stands_in_the_place_of_its_age_and_takes_no_press_from_it() {
    let mut rt = draw_it(projects());
    let (row, button) = (info(&rt, "ses_1").rect, info(&rt, "ses_1/menu").rect);
    assert_eq!(button[0] + button[2], SIZE.0 - 8.0 - 4.0, "at the end of the row");
    assert_eq!(button[1] + button[3] / 2.0, row[1] + row[3] / 2.0);
    press(&mut rt, "ses_1/menu");
    assert_eq!(rt.state.presses, [], "the chat is not opened besides");
    assert!(rt.find(&popup_key("ses_1/menu")).is_some());
}

#[test]
fn a_field_in_a_sidebar_shows_what_is_being_composed_in_it() {
    let field = |key| Node::TextInput {
        key,
        label_message: "nav.conversation",
        value: String::new(),
        placeholder_message: "nav.conversation",
        editable: true,
    };
    let form = SideSection::new("form", words("form"), vec![SidePart::Page(field("side/form"))]);
    let mut sidebar = Node::Sidebar(Box::new(ContextualSidebar {
        filter: Some(field("side/filter")),
        parts: vec![SidePart::Section(form)],
        ..ContextualSidebar::new("app/side", words("Extensions"))
    }));
    for key in ["side/filter", "side/form"] {
        sidebar.show_composition(key, "hui");
        let Some(Node::Textbox { preedit, .. }) = sidebar.find(key) else { panic!("{key} shows none") };
        assert_eq!(preedit.as_deref(), Some("hui"), "{key}");
    }
}

#[test]
fn a_row_without_a_menu_is_pressed_on_what_stands_at_its_end_as_well() {
    let marks = vec![SideMark::Words(words("本项目")), SideMark::Status(Status::Warning, words("需要登录"))];
    let package = SideRow { end: marks, ..SideRow::new("github", words("GitHub"), to(4)) };
    let package = package.lead(SideMark::Brand(BrandName::Github));
    let mut rt = draw_it(ContextualSidebar {
        parts: vec![SidePart::Row(package)],
        ..ContextualSidebar::new("app/side", words("Extensions"))
    });
    let (row, mark) = (info(&rt, "github").rect, info(&rt, "github:status").rect);
    assert_eq!(mark[0] + mark[2], row[0] + row[2], "at the end of what is pressed");
    press(&mut rt, "github:status");
    assert_eq!(rt.state.presses, [to(4)]);
}
