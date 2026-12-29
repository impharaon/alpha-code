//! Formulas and diagrams in an answer: what is asked of who draws them and when, where they stand, what is copied
//! and read, and what stands there when one is not drawn.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use rune::clipboard;

use super::*;
use crate::components::drawings::{Drawing, DrawingKind, DrawingState, Drawings, Drawn, Sight};

const ANSWER: &str = "test/answer";

/// Who draws in a test: everything it was given a size for, once the test says so.
#[derive(Default)]
pub(super) struct Drawer {
    /// What there is of a source.
    states: RefCell<BTreeMap<String, DrawingState>>,
    /// What each block showed last, and how near it was.
    seen: RefCell<BTreeMap<String, (Vec<Drawing>, Sight)>>,
    news: Cell<u64>,
}

impl Drawings for Drawer {
    fn find(&self, drawing: &Drawing) -> DrawingState {
        let states = self.states.borrow();
        let place = drawing.width.map(|width| format!("{} in {width}", drawing.source));
        let known = place.and_then(|place| states.get(&place)).or_else(|| states.get(&*drawing.source));
        known.cloned().unwrap_or(DrawingState::Awaited)
    }

    fn see(&self, viewer: &str, drawings: &[Drawing], sight: Sight) {
        self.seen.borrow_mut().insert(viewer.to_owned(), (drawings.to_vec(), sight));
    }

    fn leave(&self, viewer: &str) {
        self.seen.borrow_mut().remove(viewer);
    }

    fn news(&self, _: &str) -> u64 {
        self.news.get()
    }
}

impl Drawer {
    pub(super) fn says(&self, source: &str, state: DrawingState) {
        self.states.borrow_mut().insert(source.to_owned(), state);
        self.news.set(self.news.get() + 1);
    }

    fn draws(&self, source: &str, [width, height, ascent]: [f32; 3]) {
        let rgba: Arc<[u8]> = [9; 4].into();
        let picture = Some(Picture { width: 1, height: 1, rgba });
        self.says(source, DrawingState::Drawn(Drawn { width, height, ascent, margin: 4.0, picture, film: None }));
    }

    /// The sources a block shows, and how near it is.
    pub(super) fn block(&self, index: usize) -> (Vec<String>, Sight) {
        let seen = self.seen.borrow();
        let found = seen.get(&block(index)).map(|(drawings, sight)| {
            let sources: Vec<_> = drawings.iter().map(|drawing| drawing.source.to_string()).collect();
            (sources, *sight)
        });
        found.unwrap_or_default()
    }

    fn drawings(&self, index: usize) -> Vec<Drawing> {
        self.seen.borrow().get(&block(index)).map(|(drawings, _)| drawings.clone()).unwrap_or_default()
    }
}

fn block(index: usize) -> String {
    format!("{ANSWER}:block{index}")
}

fn answer(words: &str) -> Vec<Node> {
    nodes![Markdown::new(ANSWER, words).opens("test/figures")]
}

/// A window that shows `words` and has `drawer` draw.
fn drawn_by(drawer: &Rc<Drawer>, words: &str) -> Runtime<Window> {
    served_by(drawer, answer(words))
}

/// A window that shows `nodes` and has `drawer` draw and load.
pub(super) fn served_by(drawer: &Rc<Drawer>, nodes: Vec<Node>) -> Runtime<Window> {
    let mut rt = window(Vec::new());
    let drawings: Rc<dyn Drawings> = drawer.clone();
    rt.update(move |window: &mut Window, _| {
        window.slots.draw_with(drawings);
        window.slots.set_density(2.0);
    });
    show(&mut rt, nodes);
    rt
}

fn words_of(rt: &Runtime<Window>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|info| info.text).collect()
}

/// What is copied of all that is on the page.
fn copied(rt: &mut Runtime<Window>) -> String {
    let clipboard = clipboard::memory();
    rt.use_clipboard(&clipboard);
    let [left, top, width, height] = element(rt, &block(0)).rect;
    rt.pointer_move(left + 1.0, top + 1.0);
    rt.pointer_down(left + 1.0, top + 1.0);
    rt.pointer_move(left + width - 1.0, top + height - 1.0);
    rt.pointer_up(left + width - 1.0, top + height - 1.0);
    rt.key(KeyEvent { key: Key::Command('c'), mods: Mods::CMD });
    settle(rt);
    clipboard.text().as_deref().map(|text| text.to_string()).unwrap_or_default()
}

fn is_near(one: f32, other: f32) -> bool {
    (one - other).abs() < 0.8
}

#[test]
fn a_formula_in_a_line_is_asked_for_in_its_look_and_stands_between_the_words() {
    let drawer = Rc::<Drawer>::default();
    let words = "质能关系 $E = mc^2$ 与 `$x$`，价格 $5 到 $6。";
    let mut rt = drawn_by(&drawer, words);
    let asked = drawer.drawings(0);
    let [Drawing { kind, source, size, ink, is_dark, width, scale }] = &asked[..] else { panic!("{asked:?}") };
    assert_eq!((*kind, &**source), (DrawingKind::Line, "E = mc^2"));
    assert_eq!(
        (*size, *scale, *width, *is_dark),
        (1500, 200, None, false),
        "15 points in a text of 14, two pixels each"
    );
    let [red, green, blue, _] = Palette::LIGHT.text_primary.packed().to_be_bytes();
    assert_eq!(*ink, [red, green, blue]);
    assert_eq!(drawer.block(0).1, Sight::OnScreen);

    // Until it is there its source is, and then a line that is as high as it needs.
    let before = element(&rt, &block(0)).rect;
    let source = text("质能关系 $E = mc^2$ 与 $x$，价格 $5 到 $6。");
    assert_eq!(words_of(&rt), std::slice::from_ref(&source));
    drawer.draws("E = mc^2", [60.0, 40.0, 30.0]);
    show(&mut rt, answer(words));
    let after = element(&rt, &block(0)).rect;
    assert!(after[3] > before[3] + 10.0, "{before:?} {after:?}");
    // The source is what is read and copied.
    assert_eq!(words_of(&rt), [source]);
    assert!(format!("{:?}", rt.accessibility_tree()).contains("$E = mc^2$"));
    let copied = copied(&mut rt);
    assert!(copied.contains("质能关系 $E = mc^2$ 与"), "{copied}");
}

#[test]
fn a_formula_on_lines_of_its_own_stands_in_the_middle_between_the_words() {
    let drawer = Rc::<Drawer>::default();
    drawer.draws("\na\n= b\n", [100.0, 40.0, 30.0]);
    let mut rt = drawn_by(&drawer, "前面 $$\na\n= b\n$$ 后面");
    let drawings = drawer.drawings(0);
    assert_eq!(drawings.len(), 1);
    assert!(drawings.iter().all(|drawing| (drawing.kind, drawing.size) == (DrawingKind::Apart, 1800)), "{drawings:?}");
    let [left, top, width, _] = element(&rt, &block(0)).rect;
    let formula = element(&rt, &format!("{}.1:formula", block(0))).rect;
    // A line of 18 points and 12 more above and under it, as in the released client.
    assert!(is_near(formula[3], 40.0 + 2.0 * 30.0), "{formula:?}");
    let lines: Vec<_> = rt.elements().into_iter().filter(|info| info.text.is_some()).collect();
    let [before, picture, after] = &lines[..] else { panic!("{lines:?}") };
    assert_eq!([&before.text, &after.text].map(|text| text.as_deref()), [Some("前面"), Some("后面")]);
    assert!(is_near(picture.rect[0] + picture.rect[2] / 2.0, left + width / 2.0), "{:?} in {width}", picture.rect);
    assert!(before.rect[1] >= top - 0.5 && before.rect[1] < formula[1] && after.rect[1] > formula[1] + 90.0);
    // It is copied with the lines it was written in.
    let copied = copied(&mut rt);
    assert!(copied.contains("$$\na\n= b\n$$"), "{copied:?}");

    // One that is wider than the answer scrolls, and one with a number is as wide as that: as the widest there is, until
    // it was laid out.
    let numbered = "$$w$$\n\n```math\nn \\tag{1}\n```";
    drawer.draws("w", [2000.0, 40.0, 30.0]);
    show(&mut rt, answer(numbered));
    assert!(element(&rt, &format!("{}.0:formula", block(0))).rect[2] <= 752.0);
    let widths = |drawer: &Drawer| drawer.drawings(1).iter().map(|drawing| drawing.width).collect::<Vec<_>>();
    assert_eq!(widths(&drawer), [Some(736)]);
    drawer.draws("n \\tag{1}", [736.0, 40.0, 30.0]);
    show(&mut rt, answer(numbered));
    assert_eq!(widths(&drawer), [Some(728)]);
}

#[test]
fn a_long_formula_in_a_line_goes_on_in_the_next_one() {
    let drawer = Rc::<Drawer>::default();
    drawer.draws("long", [900.0, 20.0, 15.0]);
    let mut rt = drawn_by(&drawer, "甲 $long$ 乙");
    let widths: Vec<_> = drawer.drawings(0).iter().map(|drawing| drawing.width).collect();
    assert!(widths.contains(&None) && widths.contains(&Some(752)), "{widths:?}");
    drawer.draws("long in 752", [740.0, 44.0, 15.0]);
    show(&mut rt, answer("甲 $long$ 乙"));
    assert!(element(&rt, &block(0)).rect[3] > 60.0);
}

#[test]
fn a_formula_with_a_mistake_is_its_source_and_says_so() {
    let drawer = Rc::<Drawer>::default();
    drawer.says("\\nosuch", DrawingState::Refused("KaTeX parse error: Undefined control sequence: \\nosuch".into()));
    let mut rt =
        drawn_by(&drawer, "甲 $\\nosuch$ 乙 ${$ 丙\n\n$$\\nosuch$$\n\n```math\n\\nosuch\n```\n\n```math\n{\n```");
    let words = words_of(&rt);
    for wanted in [
        "甲 $\\nosuch$ 乙 ${$ 丙",
        "$$\\nosuch$$",
        "公式无法显示",
        "公式无法排版:Undefined control sequence: \\nosuch",
        "公式里的花括号没有配平",
    ] {
        assert!(words.iter().any(|words| words == wanted), "no {wanted} in {words:?}");
    }
    // One that could not be drawn at all is its source, with nothing to say.
    for state in [DrawingState::Lost, DrawingState::Unloaded, DrawingState::Awaited] {
        drawer.says("x", state);
        show(&mut rt, answer("$x$\n\n$$x$$\n\n```math\nx\n```"));
        assert_eq!(words_of(&rt), ["$x$", "$$x$$", "x"]);
    }
}

#[test]
fn a_table_is_as_wide_as_the_formulas_in_it() {
    let drawer = Rc::<Drawer>::default();
    let table = "| 名 | 式 |\n| --- | --- |\n| 甲 | 见 $\\frac{a}{b}$ 与 $c$ |";
    let mut rt = drawn_by(&drawer, table);
    let wide = |rt: &Runtime<Window>| {
        let cells: Vec<_> = rt.elements().into_iter().filter(|info| info.role == "cell").collect();
        cells.last().map_or(0.0, |cell| cell.rect[2])
    };
    let source = wide(&rt);
    drawer.draws("\\frac{a}{b}", [10.0, 30.0, 20.0]);
    drawer.draws("c", [7.0, 10.0, 8.0]);
    show(&mut rt, answer(table));
    assert!(wide(&rt) < source - 60.0, "{} and {source}", wide(&rt));
    drawer.draws("c", [207.0, 10.0, 8.0]);
    let before = wide(&rt);
    show(&mut rt, answer(table));
    assert!(is_near(wide(&rt), before + 200.0), "{} and {before}", wide(&rt));
}

#[test]
fn a_diagram_is_its_source_until_it_is_drawn_and_then_a_frame() {
    let drawer = Rc::<Drawer>::default();
    let source = "flowchart TD\n  A --> B";
    let written = format!("```mermaid\n{source}\n```");
    let mut rt = drawn_by(&drawer, &written);
    assert_eq!(words_of(&rt), [source]);
    drawer.draws(source, [992.0, 392.0, 392.0]);
    show(&mut rt, answer(&written));
    let frame = element(&rt, &block(0));
    assert_eq!((frame.role, frame.label.as_deref()), ("figure", Some("流程图")));
    let picture = |rt: &Runtime<Window>| {
        let is_picture = |info: &ElementInfo| info.role == "img" && info.label.as_deref() == Some("流程图");
        rt.elements().into_iter().find(is_picture).map(|info| info.rect).unwrap_or_default()
    };
    // It is as wide as the frame has room, in its own shape; a small one is as large as it is.
    let [_, _, width, height] = picture(&rt);
    assert!(is_near(width, 718.0) && is_near(height, 718.0 * 0.4), "{width}x{height}");
    press_at(&mut rt, &format!("{}:larger", block(0)));
    assert!(is_near(picture(&rt)[2], 1.25 * width));
    let asked = drawer.drawings(0);
    let looks: Vec<_> = asked.iter().map(|drawing| (drawing.width, drawing.scale, drawing.ink)).collect();
    assert!(looks.contains(&(Some(760), 200, [0; 3])) && looks.contains(&(Some(760), 250, [0; 3])), "{looks:?}");
    let clipboard = clipboard::memory();
    rt.use_clipboard(&clipboard);
    press_at(&mut rt, &format!("{}:copy", block(0)));
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some(source));
    press_at(&mut rt, &format!("{}:open", block(0)));
    assert_eq!(sent(&mut rt), [choose("test/figures", 0)]);
    press_at(&mut rt, &format!("{}:actual", block(0)));
    assert!(is_near(picture(&rt)[2], width));
    drawer.draws("small", [92.0, 42.0, 42.0]);
    show(&mut rt, answer("```mermaid\nsmall\n```"));
    assert_eq!(picture(&rt)[2..], [100.0, 50.0]);

    // While more of it may come it is not asked for.
    show(&mut rt, nodes![Markdown::new(ANSWER, "```mermaid\nflowchart").streaming(true)]);
    assert_eq!(drawer.block(0), (Vec::new(), Sight::Away));
}

#[test]
fn a_diagram_that_is_not_drawn_is_its_source_and_says_why() {
    let drawer = Rc::<Drawer>::default();
    let mut rt = drawn_by(&drawer, "");
    for (state, why) in [
        (DrawingState::Refused("Parse error on line 2:\n...".into()), "流程图语法有误:第 2 行附近"),
        (DrawingState::Lost, "流程图没能排出图形"),
        (DrawingState::Unloaded, "流程图排版组件没能加载,上面显示的是原文"),
    ] {
        drawer.says("bad", state);
        show(&mut rt, answer("```mermaid\nbad\n```"));
        assert_eq!(words_of(&rt), ["bad", "流程图无法显示", why]);
    }
    show(&mut rt, answer("```mermaid\n \n```"));
    assert!(words_of(&rt).iter().any(|words| words == "流程图内容为空"));
}

#[test]
fn only_what_is_about_to_be_seen_is_asked_for_and_what_left_is_let_go() {
    let drawer = Rc::<Drawer>::default();
    // Each is a line that is far from the next one.
    let far = "字\n\n".repeat(30);
    let words = ["a", "b", "c", "d"].map(|source| format!("${source}$\n\n{far}")).concat();
    let mut rt = drawn_by(&drawer, &words);
    let sights = |drawer: &Drawer| [0, 31, 62, 93].map(|index| drawer.block(index).1);
    assert_eq!(sights(&drawer), [Sight::OnScreen, Sight::Near, Sight::Near, Sight::Away]);
    assert_eq!(drawer.block(93).0, ["d"]);
    show(&mut rt, answer("$a$"));
    assert_eq!(drawer.seen.borrow().keys().cloned().collect::<Vec<_>>(), [block(0)]);
    show(&mut rt, Vec::new());
    assert!(drawer.seen.borrow().is_empty());
}

#[test]
fn pixels_that_are_away_leave_their_place_and_a_window_hears_what_is_new() {
    let drawer = Rc::<Drawer>::default();
    drawer.draws("x", [60.0, 40.0, 30.0]);
    let mut rt = drawn_by(&drawer, "$x$");
    let is_stale = |rt: &Runtime<Window>| rt.state.slots.is_stale();
    let before = element(&rt, &block(0)).rect;
    rt.update(|window: &mut Window, _| window.slots.redrawn(0));
    assert!(!is_stale(&rt));
    let away = Drawn { width: 60.0, height: 40.0, ascent: 30.0, margin: 4.0, picture: None, film: None };
    drawer.says("x", DrawingState::Drawn(away));
    assert!(is_stale(&rt));
    show(&mut rt, answer("$x$"));
    assert_eq!(element(&rt, &block(0)).rect, before);
}
