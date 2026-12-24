//! The screen of a terminal as the published desktop shows it (`session-rail/terminal`): the cells its
//! program wrote on a stage that is dark in either appearance, a thin cursor, what is selected, and what
//! the pointer does on it. It says which cell was meant and decides nothing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Weak};
use std::time::Duration;

use codepuppy_contracts::terminal::{
    CursorShape, TerminalColor, TerminalCursor, TerminalLine, TerminalLook, TerminalPoint, TerminalRange, TerminalView,
};
use rune::text::Span;
use rune::{
    Color, Cursor, Cycle, Drag, El, GridRow, ImePurpose, Mods, Phase, PointerEvent, TextStyle, Tx, WheelEvent, col, el,
    grid, row, text,
};

use crate::{DesktopTheme, Swatch, UiIntent};

/// The 16 colours of the palette; the published terminal keeps those of its emulator.
const PALETTE: [u32; 16] = [
    0x00_0000, 0xcd_3131, 0x0d_bc79, 0xe5_e510, 0x24_72c8, 0xbc_3fbc, 0x11_a8cd, 0xe5_e5e5, 0x66_6666, 0xf1_4c4c,
    0x23_d18b, 0xf5_f543, 0x3b_8eea, 0xd6_70d6, 0x29_b8db, 0xff_ffff,
];
const TEXT: u32 = 0xd4_d4d8;
const STAGE: u32 = 0x0a_0b0d;
const FOOT: u32 = 0x71_727a;
const SELECTED: Swatch = Swatch::rgba(0xd4d4_d840);
const EDGE: Swatch = Swatch::rgba(0xffff_ff14);

/// Rows of a terminal while nothing around it says how high it may be.
const ROWS_AT_LEAST: f32 = 24.0;
/// Room around the cells.
const PADDING: f32 = 12.0;
/// Near this edge of the cells a selection goes on beyond them.
const SCROLL_EDGE: f32 = 30.0;
const SCROLL_EVERY: Duration = Duration::from_millis(50);
/// How wide the thin cursor and the bar that says what is in sight are.
const CURSOR_WIDTH: f32 = 2.0;
const SCROLLBAR_WIDTH: f32 = 8.0;
/// Shown for the first half of a second and not for the second.
const BLINK: Cycle =
    Cycle { period: 1.06, phase: 0.0, stops: &[(0.0, 1.0), (0.5, 1.0), (0.5, 0.0), (1.0, 0.0)], still: 1.0, fps: 4.0 };

/// The keys that were held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct HeldKeys {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    /// The command key of a Mac.
    pub logo: bool,
}

impl From<Mods> for HeldKeys {
    fn from(mods: Mods) -> Self {
        // Off a Mac, Rune says `cmd` of the control key.
        let logo = mods.logo || (mods.cmd && !mods.ctrl);
        Self { shift: mods.shift, alt: mods.alt, ctrl: mods.ctrl, logo }
    }
}

/// A cell the pointer is on: in all the terminal keeps, and on its screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TerminalPlace {
    pub point: TerminalPoint,
    pub row: u16,
}

/// What became of a terminal on the page: how much fits, or what the pointer did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TerminalAct {
    /// The page has room for this many cells.
    Fits {
        columns: u16,
        rows: u16,
    },
    /// The main button went down, for the `clicks`th time in a row.
    Press {
        at: TerminalPlace,
        clicks: u8,
        held: HeldKeys,
    },
    /// It is still down, and the pointer has gone `lines` beyond the top (less than none) or the bottom.
    Drag {
        at: TerminalPlace,
        beyond: i8,
        held: HeldKeys,
    },
    /// It is up again. `dragged` says whether the pointer went anywhere meanwhile.
    Release {
        at: TerminalPlace,
        dragged: bool,
        held: HeldKeys,
    },
    SecondaryPress {
        at: TerminalPlace,
    },
    Move {
        at: TerminalPlace,
    },
    /// Turned by `lines`, upwards when they are more than none.
    Wheel {
        at: TerminalPlace,
        lines: i16,
        held: HeldKeys,
    },
}

fn swatch(color: u32) -> Color {
    Swatch::opaque(color).color()
}

/// The colour of `color`, or `own` for the terminal's.
fn color_of(color: TerminalColor, own: u32) -> Color {
    let gray = |level: u8| u32::from(level) << 16 | u32::from(level) << 8 | u32::from(level);
    swatch(match color {
        TerminalColor::Default => own,
        TerminalColor::Rgb(red, green, blue) => u32::from(red) << 16 | u32::from(green) << 8 | u32::from(blue),
        TerminalColor::Indexed(index) => match index {
            0..16 => PALETTE[usize::from(index)],
            // The cube: six steps of red, green and blue.
            16..232 => {
                let step = |of: u8| if of == 0 { 0 } else { u32::from(of) * 40 + 55 };
                let of = index - 16;
                step(of / 36) << 16 | step(of / 6 % 6) << 8 | step(of % 6)
            }
            232.. => gray((index - 232) * 10 + 8),
        },
    })
}

/// Text and background of `look`; no background is the stage's own.
fn paints(look: TerminalLook) -> (Color, Option<Color>) {
    let (text, behind) = (color_of(look.foreground, TEXT), color_of(look.background, STAGE));
    let is_own = look.background == TerminalColor::Default;
    let (text, behind) = if look.inverse { (behind, Some(text)) } else { (text, (!is_own).then_some(behind)) };
    (if look.dim { text.alpha(0.5) } else { text }, behind)
}

/// The letters from `start` to `end` in `look`.
fn span_of(look: TerminalLook, start: usize, end: usize) -> Span {
    let (ink, _) = paints(look);
    let span = Span::new(start, end).color(ink);
    let span = if look.bold { span.weight(700.0) } else { span };
    let span = if look.italic { span.italic() } else { span };
    if look.underline { span.underline(ink) } else { span }
}

/// The row `line` of a terminal, with `selected` of it.
fn row_of(line: &TerminalLine, columns: u16, selected: Option<(u16, u16)>, style: TextStyle) -> GridRow {
    let mut text = String::with_capacity(usize::from(columns));
    let mut spans = Vec::new();
    let fill_to = |text: &mut String, column: u16| {
        text.extend(std::iter::repeat_n(' ', usize::from(column).saturating_sub(text.len())));
    };
    for run in &line.runs {
        fill_to(&mut text, run.column);
        let start = text.len();
        if run.text.is_ascii() {
            text.push_str(&run.text);
        }
        fill_to(&mut text, run.column + run.columns);
        spans.push(span_of(run.look, start, text.len()));
    }
    fill_to(&mut text, columns);
    let mut row = GridRow::new(text, spans, style).color(swatch(TEXT)).byte_order(true).wraps(line.wraps);
    for run in &line.runs {
        let (ink, behind) = paints(run.look);
        if let Some(behind) = behind {
            row = row.fill(run.column, run.column + run.columns, behind);
        }
        if !run.text.is_ascii() {
            let whole = vec![span_of(run.look, 0, run.text.len())];
            row = row.cell_rich(run.column, run.columns, run.text.clone(), whole, style, ink);
        }
    }
    match selected {
        Some((from, until)) => row.fill(from, until, SELECTED.color()),
        None => row,
    }
}

/// A row as Rune draws it, and what it was made from.
struct DrawnRow {
    line: Weak<TerminalLine>,
    columns: u16,
    selected: Option<(u16, u16)>,
    style: TextStyle,
    row: Rc<GridRow>,
}

thread_local! {
    /// The rows on the screen. Rune lays a row out once, so each is kept while its line is.
    static ROWS: RefCell<Vec<DrawnRow>> = const { RefCell::new(Vec::new()) };
    /// What the wheel turned that was less than a line: it counts for the next turn.
    static TURNED: Cell<f32> = const { Cell::new(0.0) };
}

fn drawn_rows(view: &TerminalView, style: TextStyle) -> Vec<Rc<GridRow>> {
    let selected = |row: usize| {
        let of_row = |range: &&TerminalRange| usize::from(range.row) == row;
        view.selected.iter().find(of_row).map(|range| (range.from, range.until))
    };
    ROWS.with_borrow_mut(|rows| {
        rows.retain(|row| row.line.strong_count() > 0);
        let mut drawn = Vec::with_capacity(view.lines.len());
        for (index, line) in view.lines.iter().enumerate() {
            let (selected, from) = (selected(index), Arc::downgrade(line));
            let known = rows.iter().find(|row| {
                row.line.ptr_eq(&from) && (row.columns, row.selected, row.style) == (view.columns, selected, style)
            });
            let row = known.map(|row| Rc::clone(&row.row)).unwrap_or_else(|| {
                let row = Rc::new(row_of(line, view.columns, selected, style));
                rows.retain(|row| !row.line.ptr_eq(&from));
                rows.push(DrawnRow { line: from, columns: view.columns, selected, style, row: Rc::clone(&row) });
                row
            });
            drawn.push(row);
        }
        drawn
    })
}

/// Width and height of one cell in `style`.
pub(crate) fn cell_size(style: TextStyle) -> [f32; 2] {
    const SAMPLE: &str = "MMMMMMMMMMMMMMMM";
    let width = rune::text::advance(SAMPLE, style) / SAMPLE.len() as f32;
    let (_, height) = rune::text::measure("Mg", &[], style, None);
    [width.max(1.0), height.round().max(1.0)]
}

/// The place of the pointer at `x` and `y` of the cells.
fn place(view: &TerminalView, [width, height]: [f32; 2], x: f32, y: f32) -> TerminalPlace {
    let cell = |at: f32, size: f32, count: u16| (at / size).floor().clamp(0.0, f32::from(count.max(1) - 1)) as u16;
    let (column, row) = (cell(x, width, view.columns), cell(y, height, view.rows));
    TerminalPlace { point: TerminalPoint { line: view.first + u64::from(row), column }, row }
}

/// The key of the stage around the terminal keyed `key`.
pub fn stage_key(key: &str) -> String {
    format!("{key}:stage")
}

/// The key of the cursor of the terminal keyed `key`.
pub fn terminal_cursor_key(key: &str) -> String {
    format!("{key}:cursor")
}

/// The key of the line under the terminal keyed `key`.
pub fn terminal_foot_key(key: &str) -> String {
    format!("{key}:foot")
}

/// What the page knows of a terminal beside what is on its screen.
pub(crate) struct TerminalParts<'a> {
    pub(crate) label: &'a str,
    /// The open composition of the input method, shown at the cursor.
    pub(crate) preedit: Option<&'a str>,
    /// It has the keyboard.
    pub(crate) has_focus: bool,
    pub(crate) foot: String,
}

/// The terminal keyed `key`, whose acts call `dispatch`.
pub(crate) fn terminal_screen<S, F>(
    key: &'static str,
    view: &Arc<TerminalView>,
    parts: &TerminalParts<'_>,
    theme: &DesktopTheme,
    dispatch: &Rc<F>,
) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    let style = theme.typography.terminal(theme.typography.body);
    let cell = cell_size(style);
    let act = {
        let dispatch = Rc::clone(dispatch);
        move |state: &mut S, act: TerminalAct| dispatch(state, UiIntent::Terminal { terminal: key, act })
    };
    let [width, height] = cell;
    let mut cells = grid(view.columns, width, height, drawn_rows(view, style))
        .key(key)
        .label(parts.label.to_owned())
        .focusable(true)
        .cursor(Cursor::Text)
        .color(swatch(TEXT));
    if let Some(cursor) = view.cursor {
        cells = cells.grid_caret(cursor.column, cursor.row).child(cursor_of(key, cursor, cell, style, parts));
    }
    if view.scrolled > 0 {
        cells = cells.child(scrollbar(view, cell));
    }
    let on_drag = {
        let (act, view) = (act.clone(), Arc::clone(view));
        move |state: &mut S, drag: &mut Drag, tx: &mut Tx| {
            let (at, held) = (place(&view, cell, drag.x, drag.y), HeldKeys::from(drag.press_mods));
            match drag.phase {
                Phase::Down => {
                    let clicks = u8::try_from(drag.clicks).unwrap_or(u8::MAX);
                    act(state, TerminalAct::Press { at, clicks, held });
                }
                Phase::Move => {
                    // Half a cell away it is no click any more.
                    if drag.data == 0.0 && drag.dx.hypot(drag.dy) < width / 2.0 {
                        return;
                    }
                    drag.data = 1.0;
                    let bottom = f32::from(view.rows) * height;
                    let beyond = i8::from(drag.y > bottom - SCROLL_EDGE) - i8::from(drag.y < SCROLL_EDGE);
                    act(state, TerminalAct::Drag { at, beyond, held });
                    if beyond != 0 {
                        tx.drag_repeat_after(SCROLL_EVERY);
                    }
                }
                Phase::Up => act(state, TerminalAct::Release { at, dragged: drag.data != 0.0, held }),
            }
        }
    };
    let on_wheel = {
        let (act, view) = (act.clone(), Arc::clone(view));
        move |state: &mut S, wheel: WheelEvent, _: &mut Tx| {
            let turned = TURNED.get() + wheel.dy / height;
            let lines = turned.trunc();
            TURNED.set(turned - lines);
            if lines != 0.0 {
                let at = place(&view, cell, wheel.x, wheel.y);
                act(state, TerminalAct::Wheel { at, lines: lines as i16, held: wheel.mods.into() });
            }
            true
        }
    };
    let cells = cells.on_drag(on_drag).on_wheel(on_wheel);
    let on_secondary = {
        let (act, view) = (act.clone(), Arc::clone(view));
        move |state: &mut S, press: PointerEvent, _: &mut Tx| {
            act(state, TerminalAct::SecondaryPress { at: place(&view, cell, press.x, press.y) });
        }
    };
    let mut cells = cells.on_secondary_press_local(on_secondary);
    if view.hears_moves {
        let (act, view) = (act.clone(), Arc::clone(view));
        cells = cells.on_pointer_move_local(move |state: &mut S, moved: PointerEvent, _: &mut Tx| {
            if !moved.pressing {
                act(state, TerminalAct::Move { at: place(&view, cell, moved.x, moved.y) });
            }
        });
    }
    let room = el().w_full().grow(1.0).clip_rounded(0.0).child(cells).on_layout(
        move |state: &mut S, [_, _, room_width, room_height]: [f32; 4]| {
            let count = |room: f32, size: f32| (room / size).floor().clamp(1.0, 1000.0) as u16;
            act(state, TerminalAct::Fits { columns: count(room_width, width), rows: count(room_height, height) });
        },
    );
    col()
        .key(stage_key(key))
        .role("none")
        .w_full()
        .grow(1.0)
        .min_h(ROWS_AT_LEAST * height + 2.0 * PADDING)
        .padding(PADDING)
        .radius(theme.radius())
        .border(1.0, EDGE.color())
        .fill(swatch(STAGE))
        .gap(theme.space(2))
        .child(room)
        .child(
            text(parts.foot.clone())
                .key(terminal_foot_key(key))
                .font(theme.typography.regular(theme.typography.caption))
                .color(swatch(FOOT))
                .wrap(),
        )
}

/// The cursor, and at it what the input method composes.
fn cursor_of(
    key: &str,
    cursor: TerminalCursor,
    [width, height]: [f32; 2],
    style: TextStyle,
    parts: &TerminalParts<'_>,
) -> El {
    let (left, top) = (f32::from(cursor.column) * width, f32::from(cursor.row) * height);
    let mark = match cursor.shape {
        CursorShape::Bar => el().size(CURSOR_WIDTH, height),
        CursorShape::Block => el().size(width, height).opacity(0.5),
        CursorShape::Underline => el().size(width, CURSOR_WIDTH).pin(Some(0.0), None, None, Some(0.0)),
    };
    let mark = mark.fill(swatch(TEXT));
    let mark = if cursor.blinks { mark.cycle(BLINK) } else { mark };
    let mut at = row().key(terminal_cursor_key(key)).absolute(left, top).h(height).a11y_hidden();
    if let Some(composing) = parts.preedit.filter(|text| !text.is_empty()) {
        let line = Span::new(0, composing.len()).underline(swatch(TEXT));
        at = at.child(text(composing.to_owned()).font(style).color(swatch(TEXT)).fill(swatch(STAGE)).spans(vec![line]));
    }
    let at = at.child(mark);
    // The window's input method is the terminal's only while that has the keyboard.
    if parts.has_focus { at.ime_cursor().ime_purpose(ImePurpose::Terminal).ime_option_as_alt(true) } else { at }
}

/// The bar that says how far up the lines in sight are.
fn scrollbar(view: &TerminalView, [width, height]: [f32; 2]) -> El {
    let (tall, rows) = (f32::from(view.rows) * height, f32::from(view.rows));
    let all = view.above as f32 + rows;
    let thumb = (tall * rows / all).max(20.0);
    let top = (tall - thumb) * (view.above - view.scrolled) as f32 / view.above.max(1) as f32;
    let left = f32::from(view.columns) * width - SCROLLBAR_WIDTH;
    el().absolute(left, top)
        .size(SCROLLBAR_WIDTH, thumb)
        .radius(SCROLLBAR_WIDTH / 2.0)
        .fill(swatch(TEXT).alpha(0.35))
        .a11y_hidden()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
