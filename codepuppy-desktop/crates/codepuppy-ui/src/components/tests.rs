//! Behaviour of the components in a headless `rune::Runtime`: what a screen reader finds, what the
//! keyboard and the pointer do, and what a press sends to the page.

use rune::rune_a11y::{Node as A11yNode, Role as A11yRole, Toggled};
use rune::{Cx, El, ElementInfo, Env, Key, KeyEvent, Mods, Runtime};

use super::*;
use crate::i18n::{I18nCatalog, Locale};
use crate::theme::{DesktopTheme, PINGFANG, Palette, ThemeChoice};
use crate::{IconName, NativeSlots, RenderContext, WindowParts, render_node_in};

mod changes;
mod charts;
mod chat;
mod clock;
mod code;
mod composer;
mod controls;
mod data;
mod dock;
mod fields;
mod formulas;
mod markdown;
mod markdown_file;
mod overlays;
mod patterns;
mod pictures;
mod preview;
mod ranges;
mod tabbed;
mod tables;
mod times;
mod trees;

const WINDOW: (f32, f32) = (800.0, 900.0);

/// A window with one page. What the page is sent is kept in `intents`.
struct Window {
    page: Node,
    intents: Vec<UiIntent>,
    slots: NativeSlots,
}

fn view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(Locale::ZhCn);
    let parts = WindowParts { selected: None, slots: Some(&window.slots) };
    let context = RenderContext { catalog: &catalog, theme: &theme };
    let shown = render_node_in(&window.page, context, parts, |window: &mut Window, intent| window.intents.push(intent));
    theme.dress(cx);
    rune::el().w_full().h_full().child(shown).child(overlay_layer())
}

/// A window with `nodes` one under the other.
fn window(nodes: Vec<Node>) -> Runtime<Window> {
    let page = Stack::column("test/page").gap(12).padding([24, 24, 24, 24]).children(nodes).into();
    let window = Window { page, intents: Vec::new(), slots: NativeSlots::default() };
    let mut rt = Runtime::new(window, view, WINDOW, Env::new(false, 2.0));
    let [family, features] = PINGFANG;
    rt.set_family_features(family, features);
    settle(&mut rt);
    rt
}

/// The page has `nodes` now.
fn show(rt: &mut Runtime<Window>, nodes: Vec<Node>) {
    let page = Stack::column("test/page").gap(12).padding([24, 24, 24, 24]).children(nodes).into();
    rt.update(|window: &mut Window, _| window.page = page);
    settle(rt);
}

fn settle(rt: &mut Runtime<Window>) {
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

fn shown(rt: &Runtime<Window>, key: &str) -> Option<ElementInfo> {
    rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key))
}

fn element(rt: &Runtime<Window>, key: &str) -> ElementInfo {
    shown(rt, key).unwrap_or_else(|| panic!("no element {key}"))
}

/// What a screen reader finds under `key`.
fn read(rt: &Runtime<Window>, key: &str) -> A11yNode {
    let nodes = rt.accessibility_tree().nodes;
    let node = nodes.into_iter().map(|(_, node)| node).find(|node| node.author_id() == Some(key));
    node.unwrap_or_else(|| panic!("{key} is not in the accessibility tree"))
}

fn press_at(rt: &mut Runtime<Window>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    press_point(rt, x, y);
}

fn press_point(rt: &mut Runtime<Window>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn press_key(rt: &mut Runtime<Window>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::NONE });
    settle(rt);
}

fn space() -> Key {
    Key::Text(String::from(" "))
}

fn focused(rt: &Runtime<Window>) -> Option<String> {
    rt.elements().into_iter().find(|info| info.focused).and_then(|info| info.key)
}

fn focus(rt: &mut Runtime<Window>, key: &str) {
    let key = key.to_owned();
    rt.update(move |_: &mut Window, tx| tx.focus(key, true));
    settle(rt);
}

/// The keys Tab stops at from the start of the page to its end.
fn stops(rt: &mut Runtime<Window>) -> Vec<String> {
    let mut stops: Vec<String> = Vec::new();
    for _ in 0..64 {
        press_key(rt, Key::Tab);
        match focused(rt) {
            Some(key) if !stops.contains(&key) => stops.push(key),
            _ => break,
        }
    }
    stops
}

fn text(words: &str) -> String {
    words.to_owned()
}

fn sent(rt: &mut Runtime<Window>) -> Vec<UiIntent> {
    std::mem::take(&mut rt.state.intents)
}

const GO: UiIntent = UiIntent::Command("sample.go");

/// A picture in one colour.
fn picture(width: u32, height: u32) -> Picture {
    let rgba = [40, 80, 200, 255].repeat((width * height) as usize).into();
    Picture { width, height, rgba }
}

fn choose(listbox: &'static str, index: usize) -> UiIntent {
    UiIntent::Choose { listbox, index }
}

#[test]
fn a_page_finds_its_components_by_key_and_reports_what_is_wrong_with_them() {
    let page = Node::from(Stack::column("test/page").children(nodes![
        Stack::row("test/row").children(nodes![Button::new("test/go", Message::CommonRetry).press("sample.go")]),
        Tabs::new("test/tabs", text("视图"), [text("一")], 0).actions(nodes![IconButton::new(
            format!("test/{}", "add"),
            IconName::Plus,
            text("新建")
        )]),
    ]));
    assert_eq!(page.validate(), Ok(()));
    let button = page.component::<Button>("test/go").expect("the button in the row");
    assert_eq!((button.press, button.is_usable()), (Some(GO), true));
    assert!(page.component::<IconButton>("test/add").is_some(), "the action of the tabs");
    assert!(page.component::<IconButton>("test/go").is_none(), "another component");
    assert_eq!(page.find("test/go").map(Node::role), Some(Role::Button));

    let with = |node: Node| Node::from(Stack::column("test/page").child(node)).validate().map_err(|error| error.key);
    assert_eq!(with(Button::new("nodomain", text("好")).into()), Err("nodomain".into()));
    assert_eq!(with(Button::new("test/a", text("好")).press("").into()), Err("".into()));
    assert_eq!(with(Button::new("test/page", text("好")).into()), Err("test/page".into()), "one key twice");
    let untranslated = Button::new("test/a", ChoiceLabel::Message("no.such-words"));
    let page = Node::from(Stack::column("test/page").child(untranslated));
    assert_eq!(I18nCatalog::new(Locale::EnUs).missing_keys(&page), ["no.such-words"]);
}
