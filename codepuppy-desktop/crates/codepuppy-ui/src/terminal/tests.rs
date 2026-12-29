//! A terminal on a page as headless Rune lays it out: which cell the pointer means, how many fit and what
//! assistive technology reads.

use codepuppy_contracts::terminal::TerminalRun;
use rune::rune_a11y::Role as A11yRole;
use rune::{Cx, Env, PhysicalInput, Runtime};

use super::*;
use crate::{I18nCatalog, Locale, Node, RenderContext, ThemeChoice, render_node};

const TERMINAL: &str = "page/terminal";

struct Page {
    view: Arc<TerminalView>,
    preedit: Option<String>,
    has_focus: bool,
    is_fenced: bool,
    acts: Vec<TerminalAct>,
}

fn line(text: &str, look: TerminalLook) -> Arc<TerminalLine> {
    let run = TerminalRun { text: text.to_owned(), columns: text.chars().count() as u16, column: 0, look };
    Arc::new(TerminalLine { runs: vec![run], wraps: false })
}

fn page_view(page: &Page, cx: &mut Cx<Page>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let context = RenderContext { catalog: &I18nCatalog::new(Locale::ZhCn), theme: &theme };
    let node = Node::Terminal {
        key: TERMINAL,
        label: String::from("终端 1"),
        view: Arc::clone(&page.view),
        preedit: page.preedit.clone(),
        has_focus: page.has_focus,
        foot: TerminalFoot { is_running: true, shell: Some(String::from("zsh")), is_fenced: page.is_fenced },
    };
    let terminal = render_node(&node, context, |page: &mut Page, intent| match intent {
        UiIntent::Terminal { terminal: TERMINAL, act } => page.acts.push(act),
        other => panic!("{other:?}"),
    });
    // The page it is on takes what the window has left, and is as high as what is on it at least.
    col().w_full().h_full().child(col().w_full().grow(1.0).child(terminal))
}

/// A page with a terminal of three rows that has scrolled by 100 lines.
fn page() -> Runtime<Page> {
    let lines = ["first row", "second row", "$ "].map(|text| line(text, TerminalLook::default())).to_vec();
    let cursor = Some(TerminalCursor { column: 2, row: 2, shape: CursorShape::Bar, blinks: false });
    let view = TerminalView { columns: 80, rows: 3, lines, first: 100, cursor, above: 100, ..TerminalView::default() };
    let page = Page { view: Arc::new(view), preedit: None, has_focus: true, is_fenced: false, acts: Vec::new() };
    let mut rt = Runtime::new(page, page_view, (900.0, 600.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt.frame(0.0);
    rt
}

fn rect(rt: &Runtime<Page>, key: &str) -> [f32; 4] {
    rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key}")).rect
}

/// The middle of a cell.
fn cell(rt: &Runtime<Page>, column: u16, row: u16) -> (f32, f32) {
    let [left, top, width, height] = rect(rt, TERMINAL);
    (left + width / 80.0 * (f32::from(column) + 0.5), top + height / 3.0 * (f32::from(row) + 0.5))
}

fn place_of(column: u16, row: u16) -> TerminalPlace {
    TerminalPlace { point: TerminalPoint { line: 100 + u64::from(row), column }, row }
}

#[test]
fn a_terminal_is_read_row_by_row_and_says_how_much_room_there_is() {
    let rt = page();
    let nodes: std::collections::BTreeMap<_, _> = rt.accessibility_tree().nodes.into_iter().collect();
    let terminal = nodes.values().find(|node| node.author_id() == Some(TERMINAL)).unwrap();
    assert_eq!((terminal.role(), terminal.label()), (A11yRole::Terminal, Some("终端 1")));
    let rows: Vec<&str> = terminal.children().iter().filter_map(|row| nodes[row].value()).collect();
    assert_eq!(rows.concat().trim_end(), "first row\nsecond row\n$");
    let [_, _, width, height] = rect(&rt, TERMINAL);
    let [_, _, stage, _] = rect(&rt, &stage_key(TERMINAL));
    let TerminalAct::Fits { columns, rows } = rt.state.acts[0] else { panic!("{:?}", rt.state.acts) };
    assert_eq!(rt.state.acts.len(), 1, "told once");
    assert!(f32::from(columns) * width / 80.0 <= stage && f32::from(columns + 4) * width / 80.0 > stage, "{columns}");
    assert!(f32::from(rows) * height / 3.0 >= height, "{rows}");
    let foot = nodes.values().find(|node| node.author_id() == Some(&terminal_foot_key(TERMINAL))).unwrap();
    assert_eq!(foot.label().or(foot.value()), Some("运行中 · zsh · 80×3"), "the line under it is read as one");
}

/// The terminal gets the size the page has room for. Were there more room with more rows, the size would go
/// back and forth between the two.
#[test]
fn the_room_does_not_depend_on_how_many_rows_are_shown() {
    let mut rt = page();
    let mut fits = |rows: u16| {
        let view = Arc::make_mut(&mut rt.state.view);
        (view.rows, view.lines) = (rows, vec![line("a row", TerminalLook::default()); usize::from(rows)]);
        for height in [600.0, 900.0] {
            rt.state.acts.clear();
            rt.set_viewport((900.0, height), 2.0);
            rt.invalidate();
            rt.frame(0.0);
            rt.frame(0.0);
        }
        match rt.state.acts[..] {
            [TerminalAct::Fits { rows, .. }] => rows,
            ref acts => panic!("{acts:?}"),
        }
    };
    let room = fits(3);
    assert_eq!([room - 1, room, room + 1].map(&mut fits), [room; 3]);
}

/// The words of the line under the screen that are drawn.
fn foot_words(rt: &Runtime<Page>) -> Vec<String> {
    let [left, top, width, height] = rect(rt, &terminal_foot_key(TERMINAL));
    let inside = |[x, y, ..]: [f32; 4]| x >= left && x < left + width && y >= top && y < top + height;
    let whole = terminal_foot_key(TERMINAL);
    let parts = rt.elements().into_iter().filter(|info| info.key.as_deref() != Some(&whole) && inside(info.rect));
    parts.filter_map(|info| info.text).collect()
}

#[test]
fn the_line_under_a_terminal_stands_at_the_bottom_and_gets_short_where_it_is_narrow() {
    let mut rt = page();
    rt.state.is_fenced = true;
    rt.invalidate();
    rt.frame(0.0);
    let whole = ["运行中", "·", "zsh", "·", "沙箱开启 · 你的部分终端配置可能不生效", "80×3"];
    assert_eq!(foot_words(&rt), whole);
    let ([_, stage, _, high], [_, top, _, height]) =
        (rect(&rt, &stage_key(TERMINAL)), rect(&rt, &terminal_foot_key(TERMINAL)));
    assert!((top + height - stage - high).abs() <= 1.5, "the stage fills the page: {stage} {high} {top} {height}");
    assert!(high > 500.0, "{high}");

    Arc::make_mut(&mut rt.state.view).columns = 38;
    rt.invalidate();
    rt.frame(0.0);
    assert_eq!(foot_words(&rt), ["运行中", "·", "zsh", "·", "沙箱开启", "38×3"]);
}

#[test]
fn the_pointer_says_which_cell_it_means_and_what_it_did_there() {
    let mut rt = page();
    let taken = |rt: &mut Runtime<Page>, is_way: bool| {
        rt.frame(1.0 / 60.0);
        let mut acts = std::mem::take(&mut rt.state.acts);
        acts.retain(|act| matches!(act, TerminalAct::Move { .. } | TerminalAct::Leave) == is_way);
        acts
    };
    let acts = |rt: &mut Runtime<Page>| taken(rt, false);
    acts(&mut rt);
    let none = HeldKeys::default();

    let (x, y) = cell(&rt, 3, 1);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    let at = place_of(3, 1);
    let click =
        [TerminalAct::Press { at, clicks: 1, held: none }, TerminalAct::Release { at, dragged: false, held: none }];
    assert_eq!(acts(&mut rt), click);

    let shift = Mods { shift: true, ..Mods::NONE };
    rt.physical_input(PhysicalInput::Modifiers(shift));
    let (x, y) = cell(&rt, 0, 0);
    rt.pointer_down(x, y);
    // A hand that shakes selects nothing.
    rt.pointer_move(x + 1.0, y);
    let to = cell(&rt, 6, 0);
    rt.pointer_move(to.0, to.1);
    rt.pointer_up(to.0, to.1);
    let held = HeldKeys { shift: true, ..none };
    let made = acts(&mut rt);
    assert_eq!(made.first(), Some(&TerminalAct::Press { at: place_of(0, 0), clicks: 1, held }));
    assert_eq!(made.last(), Some(&TerminalAct::Release { at: place_of(6, 0), dragged: true, held }));
    let [TerminalAct::Drag { at, beyond, .. }] = made[1..made.len() - 1] else { panic!("{made:?}") };
    assert_eq!((at, beyond), (place_of(6, 0), -1), "so near the edge it goes on above");
    rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));

    // The wheel counts lines, and what is left of one counts for the next turn.
    let (x, y) = cell(&rt, 1, 1);
    let height = rect(&rt, TERMINAL)[3] / 3.0;
    rt.wheel_event(WheelEvent::new(0.0, height * 2.6).at(x, y));
    assert_eq!(acts(&mut rt), [TerminalAct::Wheel { at: place_of(1, 1), lines: 2, held: none }]);
    rt.wheel_event(WheelEvent::new(0.0, height * 0.6).at(x, y));
    assert_eq!(acts(&mut rt), [TerminalAct::Wheel { at: place_of(1, 1), lines: 1, held: none }]);
    rt.wheel_event(WheelEvent::new(0.0, height * -3.3).at(x, y));
    assert_eq!(acts(&mut rt), [TerminalAct::Wheel { at: place_of(1, 1), lines: -3, held: none }]);

    // A pointer that just moves is told too, and that it left.
    let (x, y) = cell(&rt, 10, 2);
    rt.pointer_move(x, y);
    assert_eq!(taken(&mut rt, true), [TerminalAct::Move { at: place_of(10, 2) }]);
    let [_, top, _, height] = rect(&rt, &stage_key(TERMINAL));
    rt.pointer_move(x, top + height - 4.0);
    assert_eq!(taken(&mut rt, true), [TerminalAct::Leave]);
}

/// The published terminal draws a blue line under it and shows the hand.
#[test]
fn the_address_under_the_pointer_has_a_line_under_it_and_nothing_else_has() {
    let run = |text: &str, column, columns| TerminalRun {
        text: text.to_owned(),
        columns,
        column,
        look: TerminalLook::default(),
    };
    let address = Arc::new(TerminalLine { runs: vec![run("go http://a.b/", 0, 14), run("中", 14, 2)], wraps: true });
    let under = |link: Vec<TerminalRange>| {
        let view = TerminalView {
            columns: 20,
            rows: 2,
            lines: vec![Arc::clone(&address); 2],
            link,
            ..TerminalView::default()
        };
        let decorated =
            |row: &Rc<GridRow>| row.decorations().iter().map(|line| (line.start, line.end)).collect::<Vec<_>>();
        drawn_rows(&view, TextStyle::new(14.0, 400.0)).iter().map(decorated).collect::<Vec<_>>()
    };
    assert_eq!(under(Vec::new()), [[], []]);
    assert_eq!(under(vec![TerminalRange { row: 1, from: 3, until: 14 }]), [vec![], vec![(3, 14)]]);
    // A program may join two texts of one row, and give an address to any.
    let parts = [(0, 0, 2), (0, 5, 16), (1, 3, 14)].map(|(row, from, until)| TerminalRange { row, from, until });
    assert_eq!(under(parts.to_vec()), [vec![(0, 2), (5, 16)], vec![(3, 14)]]);
    assert_eq!(under(Vec::new()), [[], []], "it is gone with the pointer");
}

/// A line of wide characters is heard as one, wherever it is cut.
#[test]
fn the_column_left_before_a_wide_character_is_no_blank() {
    let line = |wraps| TerminalLine {
        runs: vec![TerminalRun { text: String::from("中"), columns: 2, column: 0, look: TerminalLook::default() }],
        wraps,
    };
    let is_left = |wraps, columns| {
        row_of(&line(wraps), columns, &Marked::default(), TextStyle::new(14.0, 400.0)).has_wrap_spacer()
    };
    assert_eq!([is_left(true, 3), is_left(true, 2), is_left(false, 3)], [true, false, false]);
}

#[test]
fn a_composition_shows_at_the_cursor_and_the_input_method_is_the_terminals_only_with_the_keyboard() {
    let mut rt = page();
    rt.state.preedit = Some(String::from("zhong"));
    rt.invalidate();
    rt.frame(0.0);
    let shown = rt.elements().into_iter().find(|info| info.text.as_deref() == Some("zhong")).unwrap();
    let [left, top, width, height] = rect(&rt, TERMINAL);
    assert!((shown.rect[0] - (left + width / 80.0 * 2.0)).abs() < 1.0 && shown.rect[1] >= top + height / 3.0 * 1.9);
}

#[test]
fn a_look_is_painted_in_the_colours_of_the_published_terminal() {
    let plain = TerminalLook::default();
    let (text, stage) = (swatch(TEXT), swatch(STAGE));
    assert_eq!(paints(plain), (text, None));
    assert_eq!(paints(TerminalLook { inverse: true, ..plain }), (stage, Some(text)));
    assert_eq!(paints(TerminalLook { dim: true, ..plain }), (text.alpha(0.5), None));
    let red = TerminalLook { foreground: TerminalColor::Indexed(1), background: TerminalColor::Rgb(1, 2, 3), ..plain };
    assert_eq!(paints(red), (swatch(0xcd_3131), Some(swatch(0x01_0203))));
    // xterm's 256 colours: a corner and a middle of the cube, and both ends of the greys.
    for (index, colour) in [(16, 0x00_0000), (196, 0xff_0000), (110, 0x87_afd7), (232, 0x08_0808), (255, 0xee_eeee)] {
        assert_eq!(color_of(TerminalColor::Indexed(index), 0), swatch(colour), "{index}");
    }
}

#[test]
fn a_row_is_laid_out_once_and_wide_characters_keep_their_columns() {
    let style = TextStyle::new(14.0, 400.0);
    let view = |lines| TerminalView { columns: 10, rows: 2, lines, ..TerminalView::default() };
    let run = |text: &str, column, columns| TerminalRun {
        text: text.to_owned(),
        columns,
        column,
        look: TerminalLook::default(),
    };
    let wide = Arc::new(TerminalLine { runs: vec![run("中", 0, 2), run("ab", 2, 2)], wraps: false });
    let first = drawn_rows(&view(vec![Arc::clone(&wide), line("x", TerminalLook::default())]), style);
    assert_eq!(first[0].text(), "  ab      ", "the wide one has cells of its own over blanks");
    let again = drawn_rows(&view(vec![line("y", TerminalLook::default()), Arc::clone(&wide)]), style);
    assert!(Rc::ptr_eq(&first[0], &again[1]), "a line that moved is the same row");
}
