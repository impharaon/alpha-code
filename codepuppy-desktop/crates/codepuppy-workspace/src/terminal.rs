//! The screen of one terminal (writer `terminal-lease`): what its program wrote, as the cells a user
//! sees, with the lines above it, what is selected of them and the answers the program waits for. The
//! screen itself is `vt100`'s; this adds what a user and a program ask of a terminal beside it.

use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::terminal::{
    CursorShape, TerminalColor, TerminalCursor, TerminalLine, TerminalLook, TerminalPoint, TerminalRange, TerminalRun,
    TerminalView,
};
use vt100::{Cell, Color, CursorStyle, MouseProtocolEncoding, MouseProtocolMode, Parser, Screen};

use crate::{MouseEncoding, MouseReports, TerminalModes};

/// Lines kept above the screen of one terminal; the oldest go first.
pub const TERMINAL_LINES: usize = 10_000;
/// Text and background of a terminal, as red, green and blue: a program may ask for them.
pub const TERMINAL_COLORS: [[u8; 3]; 2] = [[0xd4, 0xd4, 0xd8], [0x0a, 0x0b, 0x0d]];

/// What of a terminal a pointer selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalSelect {
    /// The pointer went down here: nothing is selected, and a [`Self::To`] selects from here on.
    From(TerminalPoint),
    To(TerminalPoint),
    /// The word, path or address here.
    Word(TerminalPoint),
    /// The row here.
    Row(TerminalPoint),
    Nothing,
}

/// What the program asked for that is not on the screen.
#[derive(Debug, Default)]
struct Asked {
    answers: Vec<u8>,
    /// Lines that went from the top of those kept.
    gone: u64,
    /// Letters stand for lines and corners (`ESC ( 0`).
    draws: bool,
}

impl vt100::Callbacks for Asked {
    fn unhandled_csi(&mut self, screen: &mut Screen, first: Option<u8>, _: Option<u8>, given: &[&[u16]], last: char) {
        let number = given.first().and_then(|given| given.first()).copied().unwrap_or(0);
        match (first, last, number) {
            (None, 'n', 5) => self.answers.extend_from_slice(b"\x1b[0n"),
            (None, 'n', 6) => {
                let (row, column) = screen.cursor_position();
                let column = column.min(screen.size().1.get() - 1);
                self.answers.extend_from_slice(format!("\x1b[{};{}R", row + 1, column + 1).as_bytes());
            }
            // A VT220 with colours, as the published terminal calls itself.
            (None, 'c', 0) => self.answers.extend_from_slice(b"\x1b[?62;22c"),
            (Some(b'>'), 'c', 0) => self.answers.extend_from_slice(b"\x1b[>1;10;0c"),
            _ => {}
        }
    }

    fn unhandled_osc(&mut self, _: &mut Screen, given: &[&[u8]]) {
        let [text, background] = TERMINAL_COLORS;
        let (which, [red, green, blue]) = match given {
            [b"10", b"?"] => (10, text),
            [b"11", b"?"] => (11, background),
            _ => return,
        };
        let answer = format!("\x1b]{which};rgb:{red:02x}{red:02x}/{green:02x}{green:02x}/{blue:02x}{blue:02x}\x1b\\");
        self.answers.extend_from_slice(answer.as_bytes());
    }

    fn unhandled_escape(&mut self, _: &mut Screen, first: Option<u8>, _: Option<u8>, last: u8) {
        if first == Some(b'(') {
            self.draws = last == b'0';
        }
    }

    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, alternate_screen: bool) {
        self.gone += u64::from(!alternate_screen);
    }
}

/// Where a program is in a sequence while its letters stand for lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Within {
    #[default]
    Text,
    Escape,
    /// After `ESC` and a byte one more belongs to.
    Pair,
    Control,
    /// A title or another string nobody sees.
    Hidden,
}

/// The characters the letters from `` ` `` to `~` stand for in the line drawing set of a VT100.
const DRAWN: [char; 31] = [
    '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─', '⎼', '⎽', '├', '┤', '┴',
    '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
];

impl Within {
    /// Puts `byte` in `out`, as the character it stands for when it is a letter to be seen.
    fn draw(&mut self, byte: u8, out: &mut Vec<u8>) {
        if *self == Self::Text
            && let Some(drawn) = byte.checked_sub(b'`').and_then(|letter| DRAWN.get(usize::from(letter)))
        {
            out.extend_from_slice(drawn.encode_utf8(&mut [0; 4]).as_bytes());
            return;
        }
        *self = match (*self, byte) {
            (_, 0x1b) => Self::Escape,
            (Self::Escape, b'[') => Self::Control,
            (Self::Escape, b']' | b'P' | b'X' | b'^' | b'_') => Self::Hidden,
            (Self::Escape, 0x20..=0x2f) => Self::Pair,
            (Self::Control, 0x40..=0x7e) | (Self::Hidden, 0x07) | (Self::Text | Self::Escape | Self::Pair, _) => {
                Self::Text
            }
            (within, _) => within,
        };
        out.push(byte);
    }
}

/// One terminal's screen and the lines above it.
pub struct TerminalScreen {
    parser: Parser<Asked>,
    within: Within,
    /// The last byte written was a `(`: the next may choose a set of characters.
    after_paren: bool,
    from: Option<TerminalPoint>,
    /// First and last place selected, both of them included.
    selected: Option<(TerminalPoint, TerminalPoint)>,
    view: Arc<TerminalView>,
}

impl std::fmt::Debug for TerminalScreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalScreen").field("view", &self.view).finish_non_exhaustive()
    }
}

impl TerminalScreen {
    pub fn new(columns: u16, rows: u16) -> Self {
        let parser = Parser::new_with_callbacks(cells(rows), cells(columns), TERMINAL_LINES, Asked::default());
        let mut screen =
            Self { parser, within: Within::Text, after_paren: false, from: None, selected: None, view: Arc::default() };
        screen.look();
        screen
    }

    /// Takes the next bytes the program wrote; they may end in the middle of anything. Returns what it is
    /// to be told. What is new is in sight, whatever was before.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let was_alternate = self.parser.screen().alternate_screen();
        // The screen says which set of characters is chosen only once it has read that, so it reads up
        // to there first.
        for part in bytes.split_inclusive(|byte| std::mem::replace(&mut self.after_paren, *byte == b'(')) {
            if self.parser.callbacks().draws {
                let mut drawn = Vec::with_capacity(part.len());
                part.iter().for_each(|byte| self.within.draw(*byte, &mut drawn));
                self.parser.process(&drawn);
            } else {
                self.within = Within::Text;
                self.parser.process(part);
            }
        }
        let screen = self.parser.screen_mut();
        screen.set_scrollback(0);
        if screen.alternate_screen() != was_alternate {
            self.select(TerminalSelect::Nothing);
        }
        std::mem::take(&mut self.parser.callbacks_mut().answers)
    }

    /// Gives the screen another size. What was selected is not where it was.
    pub fn resize(&mut self, columns: u16, rows: u16) {
        self.parser.set_size(cells(rows), cells(columns));
        self.select(TerminalSelect::Nothing);
    }

    /// Moves what is in sight `lines` up, or down when they are negative, as far as there are lines.
    pub fn scroll(&mut self, lines: isize) {
        let screen = self.parser.screen_mut();
        screen.set_scrollback(screen.scrollback().saturating_add_signed(lines));
    }

    pub fn select(&mut self, select: TerminalSelect) {
        self.selected = match select {
            TerminalSelect::From(point) => {
                self.from = Some(point);
                None
            }
            TerminalSelect::To(point) => self.from.map(|from| (from.min(point), from.max(point))),
            TerminalSelect::Word(point) => self.word(point),
            TerminalSelect::Row(point) => {
                let row = self.row(point.line);
                let last = pieces(&row).filter(|piece| !piece.text.trim().is_empty()).last();
                last.map(|last| (TerminalPoint { column: 0, ..point }, TerminalPoint { column: last.last(), ..point }))
            }
            TerminalSelect::Nothing => {
                self.from = None;
                None
            }
        };
    }

    /// The word around `point`: letters, digits and what paths and addresses are made of.
    fn word(&mut self, point: TerminalPoint) -> Option<(TerminalPoint, TerminalPoint)> {
        let row = self.row(point.line);
        let is_word = |text: &str| text.starts_with(|c: char| c.is_alphanumeric() || "_-./~@+".contains(c));
        let mut word: Option<(u16, u16)> = None;
        for piece in pieces(&row) {
            let goes_on = word.filter(|(_, last)| last + 1 == piece.column);
            if !(is_word(piece.text) && goes_on.is_some()) && word.is_some_and(|(_, last)| last >= point.column) {
                break;
            }
            word = is_word(piece.text).then(|| (goes_on.map_or(piece.column, |(from, _)| from), piece.last()));
        }
        let (from, last) = word.filter(|(from, last)| (from..=last).contains(&&point.column))?;
        Some((TerminalPoint { column: from, ..point }, TerminalPoint { column: last, ..point }))
    }

    /// The selected text: a line that goes on in the next row is one line, and no line ends in blanks.
    pub fn selected_text(&mut self) -> String {
        let Some((first, last)) = self.selected else { return String::new() };
        let mut text = String::new();
        self.read(first.line, last.line, |line, row| {
            let mut next = if line == first.line { first.column } else { 0 };
            let end = if line == last.line { last.column } else { u16::MAX };
            let mut part = String::new();
            for piece in pieces(row) {
                if piece.last() < next || piece.column > end {
                    continue;
                }
                part.extend(std::iter::repeat_n(' ', usize::from(piece.column.saturating_sub(next))));
                part.push_str(piece.text);
                next = piece.last() + 1;
            }
            text.push_str(if row.wraps { &part } else { part.trim_end() });
            if line < last.line && !row.wraps {
                text.push('\n');
            }
        });
        text
    }

    /// The address at `point`, which may go on from the row above or in the one below.
    pub fn link_at(&mut self, point: TerminalPoint) -> Option<String> {
        let mut line = point.line;
        while line > 0 && self.row(line - 1).wraps {
            line -= 1;
        }
        let (mut text, mut at) = (String::new(), None);
        loop {
            let row = self.row(line);
            let mut next = 0;
            for piece in pieces(&row) {
                text.extend(std::iter::repeat_n(' ', usize::from(piece.column.saturating_sub(next))));
                next = piece.last() + 1;
                if line == point.line && (piece.column..next).contains(&point.column) {
                    at = Some(text.len());
                }
                text.push_str(piece.text);
            }
            if !row.wraps {
                break;
            }
            line += 1;
        }
        link_in(&text, at?).map(str::to_owned)
    }

    /// How the program wants keys, pastes and the pointer told.
    pub fn modes(&self) -> TerminalModes {
        let screen = self.parser.screen();
        TerminalModes {
            application_cursor: screen.application_cursor(),
            bracketed_paste: screen.bracketed_paste(),
            alternate_screen: screen.alternate_screen(),
            mouse: match screen.mouse_protocol_mode() {
                MouseProtocolMode::None => MouseReports::None,
                MouseProtocolMode::Press => MouseReports::Presses,
                MouseProtocolMode::PressRelease => MouseReports::PressesAndReleases,
                MouseProtocolMode::ButtonMotion => MouseReports::Drags,
                MouseProtocolMode::AnyMotion => MouseReports::Moves,
            },
            mouse_encoding: match screen.mouse_protocol_encoding() {
                MouseProtocolEncoding::Default => MouseEncoding::Bytes,
                MouseProtocolEncoding::Utf8 => MouseEncoding::Utf8,
                MouseProtocolEncoding::Sgr => MouseEncoding::Sgr,
            },
        }
    }

    /// What is in sight now. A row that did not change is the one of the last view.
    pub fn look(&mut self) -> Arc<TerminalView> {
        let screen = self.parser.screen();
        let (rows, columns) = screen.size();
        let (rows, columns) = (rows.get(), columns.get());
        let (above, scrolled) = (screen.scrollback_len(), screen.scrollback());
        let first = self.parser.callbacks().gone + (above - scrolled) as u64;
        let kept = |line: TerminalLine, row: u16| {
            // It may have moved up since.
            let moved = first.saturating_sub(self.view.first) + u64::from(row);
            let known = [usize::from(row), usize::try_from(moved).unwrap_or(usize::MAX)];
            let known = known.into_iter().filter_map(|row| self.view.lines.get(row)).find(|known| ***known == line);
            known.map_or_else(|| Arc::new(line), Arc::clone)
        };
        let lines = (0..rows).map(|row| kept(line_of(screen, row), row)).collect();
        let (row, column) = screen.cursor_position();
        let (shape, blinks) = match screen.cursor_style() {
            CursorStyle::Default | CursorStyle::BlinkVerticalBar => (CursorShape::Bar, true),
            CursorStyle::SteadyVerticalBar => (CursorShape::Bar, false),
            CursorStyle::BlinkBlock => (CursorShape::Block, true),
            CursorStyle::SteadyBlock => (CursorShape::Block, false),
            CursorStyle::BlinkUnderline => (CursorShape::Underline, true),
            CursorStyle::SteadyUnderline => (CursorShape::Underline, false),
        };
        let cursor = TerminalCursor { column: column.min(columns - 1), row, shape, blinks };
        let selected = self.selected.map(|(from, last)| {
            let in_sight = (0..rows).map(|row| (row, first + u64::from(row)));
            let chosen = in_sight.filter(move |(_, line)| (from.line..=last.line).contains(line));
            chosen.map(move |(row, line)| TerminalRange {
                row,
                from: if line == from.line { from.column } else { 0 },
                until: if line == last.line { (last.column + 1).min(columns) } else { columns },
            })
        });
        self.view = Arc::new(TerminalView {
            columns,
            rows,
            lines,
            first,
            cursor: (scrolled == 0 && !screen.hide_cursor()).then_some(cursor),
            selected: selected.into_iter().flatten().collect(),
            above,
            scrolled,
            hears_moves: screen.mouse_protocol_mode() == MouseProtocolMode::AnyMotion,
        });
        Arc::clone(&self.view)
    }

    /// The row `line`; an empty one when it is gone or not there yet.
    fn row(&mut self, line: u64) -> TerminalLine {
        let mut found = TerminalLine::default();
        self.read(line, line, |_, row| found = row.clone());
        found
    }

    /// Has `each` read the rows from `first` to `last`, as far as they are kept.
    fn read(&mut self, first: u64, last: u64, mut each: impl FnMut(u64, &TerminalLine)) {
        let gone = self.parser.callbacks().gone;
        let screen = self.parser.screen_mut();
        let in_sight = screen.scrollback();
        let (above, rows) = (screen.scrollback_len() as u64, u64::from(screen.size().0.get()));
        let mut line = first.max(gone);
        while line <= last && line < gone + above + rows {
            let top = (line - gone).min(above);
            screen.set_scrollback(usize::try_from(above - top).unwrap_or(0));
            let until = (gone + top + rows).min(last.saturating_add(1));
            for line in line..until {
                each(line, &line_of(screen, u16::try_from(line - gone - top).unwrap_or(u16::MAX)));
            }
            line = until;
        }
        screen.set_scrollback(in_sight);
    }
}

impl Default for TerminalScreen {
    /// As large as a terminal is taken to be before anybody saw it.
    fn default() -> Self {
        Self::new(80, 24)
    }
}

/// What is shown of a terminal, and how its program wants to hear the user.
#[derive(Clone, Debug, Default)]
pub struct TerminalShown {
    pub view: Arc<TerminalView>,
    pub modes: TerminalModes,
}

/// A terminal somebody holds. Whoever looks at it never waits for whoever changes it.
#[derive(Debug, Default)]
pub(crate) struct HeldTerminal {
    screen: Mutex<TerminalScreen>,
    shown: Mutex<TerminalShown>,
}

impl HeldTerminal {
    pub(crate) fn change<R>(&self, act: impl FnOnce(&mut TerminalScreen) -> R) -> R {
        let mut screen = self.screen.lock().unwrap_or_else(PoisonError::into_inner);
        let done = act(&mut screen);
        let shown = TerminalShown { view: screen.look(), modes: screen.modes() };
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = shown;
        done
    }

    pub(crate) fn shown(&self) -> TerminalShown {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// A terminal has at least one cell each way.
fn cells(count: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(count).unwrap_or(std::num::NonZeroU16::MIN)
}

fn color_of(color: Color) -> TerminalColor {
    match color {
        Color::Default => TerminalColor::Default,
        Color::Idx(index) => TerminalColor::Indexed(index),
        Color::Rgb(red, green, blue) => TerminalColor::Rgb(red, green, blue),
    }
}

fn look_of(cell: &Cell) -> TerminalLook {
    TerminalLook {
        foreground: color_of(cell.fgcolor()),
        background: color_of(cell.bgcolor()),
        bold: cell.bold(),
        dim: cell.dim(),
        italic: cell.italic(),
        underline: cell.underline(),
        inverse: cell.inverse(),
    }
}

/// Whether a blank in this look is seen.
fn shows_blank(look: TerminalLook) -> bool {
    look.background != TerminalColor::Default || look.inverse || look.underline
}

fn line_of(screen: &Screen, row: u16) -> TerminalLine {
    let mut runs: Vec<TerminalRun> = Vec::new();
    // Between two words of a line that goes on, a blank at the end of the row counts.
    let wraps = screen.row_wrapped(row);
    for column in 0..screen.size().1.get() {
        // A line above the screen ends where its text does.
        let Some(cell) = screen.cell(row, column) else { break };
        if cell.is_wide_continuation() {
            continue;
        }
        let text = if cell.has_contents() { cell.contents() } else { " " };
        let look = look_of(cell);
        let is_plain = text.len() == 1;
        match runs.last_mut() {
            Some(run) if is_plain && run.look == look && run.text.is_ascii() && run.column + run.columns == column => {
                run.text.push_str(text);
                run.columns += 1;
            }
            _ if text == " " && !shows_blank(look) && !(wraps && cell.has_contents()) => {}
            _ => runs.push(TerminalRun {
                column,
                columns: if cell.is_wide() { 2 } else { 1 },
                text: text.to_owned(),
                look,
            }),
        }
    }
    if let Some(run) = runs.last_mut().filter(|run| !wraps && !shows_blank(run.look) && run.text.is_ascii()) {
        run.text.truncate(run.text.trim_end().len());
        run.columns = u16::try_from(run.text.len()).unwrap_or(run.columns);
    }
    TerminalLine { runs, wraps }
}

/// What stands in one cell, or in the two a wide character takes.
#[derive(Clone, Copy)]
struct Piece<'a> {
    column: u16,
    columns: u16,
    text: &'a str,
}

impl Piece<'_> {
    /// The last column it takes.
    const fn last(&self) -> u16 {
        self.column + self.columns - 1
    }
}

fn pieces(row: &TerminalLine) -> impl Iterator<Item = Piece<'_>> {
    row.runs.iter().flat_map(|run| {
        let letters = if run.text.is_ascii() { run.text.len() } else { 0 };
        let letter =
            |at: usize| Some(Piece { column: run.column + at as u16, columns: 1, text: run.text.get(at..=at)? });
        let whole = (letters == 0).then_some(Piece { column: run.column, columns: run.columns, text: &run.text });
        (0..letters).filter_map(letter).chain(whole)
    })
}

/// What an address begins with that the user can open: a page or a letter.
const SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];

/// The address `text` has at the byte `at`. The punctuation behind one is not part of it, and one of
/// eight characters or fewer is none.
fn link_in(text: &str, at: usize) -> Option<&str> {
    let is_part = |c: char| c.is_ascii_alphanumeric() || "_-.~:/?#@!$&*+,;=%".contains(c);
    let mut from = 0;
    while let Some(rest) = text.get(from..) {
        let begins = |scheme: &&&str| rest.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme));
        let Some(scheme) = SCHEMES.iter().find(begins) else {
            from += rest.chars().next()?.len_utf8();
            continue;
        };
        let end = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
        let link = rest[..end].trim_end_matches(|c| ".,;!?)]".contains(c));
        if (from..from + link.len()).contains(&at) {
            return (link.len() > 8 && link.len() > scheme.len()).then_some(link);
        }
        from += end;
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn screen(written: &str) -> TerminalScreen {
        let mut whole = TerminalScreen::new(20, 5);
        whole.feed(written.as_bytes());
        // However the bytes are cut, they show the same.
        let mut cut = TerminalScreen::new(20, 5);
        written.as_bytes().iter().for_each(|byte| drop(cut.feed(&[*byte])));
        assert_eq!(whole.look(), cut.look());
        whole
    }

    fn rows(screen: &mut TerminalScreen) -> Vec<String> {
        screen.look().lines.iter().map(|line| line.text()).collect()
    }

    const fn at(line: u64, column: u16) -> TerminalPoint {
        TerminalPoint { line, column }
    }

    #[test]
    fn a_program_draws_on_a_screen_of_its_own_and_leaves_the_first_as_it_was() {
        let mut screen = screen("$ vim\r\n");
        let cursor = screen.look().cursor;
        // What `vim` writes to take the screen: the second one, cleared, its last row in reverse.
        screen.feed(b"\x1b[?1049h\x1b[?1h\x1b[?2004h\x1b[H\x1b[2J~\x1b[5;1H\x1b[7mfile\x1b[m\x1b[1;3Hx");
        let shown = screen.look();
        assert_eq!(rows(&mut screen), ["~ x", "", "", "", "file"]);
        let inverse = TerminalLook { inverse: true, ..TerminalLook::default() };
        let last = TerminalRun { column: 0, columns: 4, text: String::from("file"), look: inverse };
        assert_eq!((shown.lines[4].runs.as_slice(), shown.above), ([last].as_slice(), 0));
        assert_eq!(shown.cursor.map(|cursor| (cursor.column, cursor.row)), Some((3, 0)));
        let modes = screen.modes();
        assert!(modes.alternate_screen && modes.application_cursor && modes.bracketed_paste);

        screen.feed(b"\x1b[?2004l\x1b[?1l\x1b[?1049l");
        assert_eq!((rows(&mut screen)[0].as_str(), screen.look().cursor), ("$ vim", cursor));
        assert_eq!(screen.modes(), TerminalModes::default());
    }

    #[test]
    fn colours_wide_characters_and_drawn_lines_keep_their_columns() {
        let mut screen =
            screen("\x1b[1;31mred\x1b[0m \x1b[48;5;24m中\x1b[38;2;1;2;3mx\x1b[m\r\n\x1b(0lqk\x1b[2Cx\x1b(Bq");
        let shown = screen.look();
        let run = |row: usize, index: usize| {
            let run = &shown.lines[row].runs[index];
            (run.column, run.columns, run.text.clone(), run.look.foreground, run.look.background)
        };
        use TerminalColor::{Default as Own, Indexed, Rgb};
        assert_eq!(run(0, 0), (0, 3, String::from("red"), Indexed(1), Own));
        assert!(shown.lines[0].runs[0].look.bold);
        assert_eq!(run(0, 1), (4, 2, String::from("中"), Own, Indexed(24)));
        assert_eq!(run(0, 2), (6, 1, String::from("x"), Rgb(1, 2, 3), Indexed(24)));
        assert_eq!(shown.lines[1].text(), "┌─┐  │q", "letters are lines only while the program says so");
    }

    #[test]
    fn a_program_is_answered_what_it_asks_of_a_terminal() {
        let mut screen = TerminalScreen::new(20, 5);
        assert_eq!(screen.feed(b"ab\x1b[6n\x1b[5n\x1b[c"), b"\x1b[1;3R\x1b[0n\x1b[?62;22c");
        assert_eq!(screen.feed(b"\x1b]11;?\x07"), b"\x1b]11;rgb:0a0a/0b0b/0d0d\x1b\\");
        assert_eq!(screen.feed(b"plain"), b"");
    }

    #[test]
    fn lines_above_the_screen_are_kept_and_come_into_sight() {
        let mut screen = TerminalScreen::new(20, 5);
        (0..12).for_each(|line| drop(screen.feed(format!("{line}\r\n").as_bytes())));
        assert_eq!(rows(&mut screen), ["8", "9", "10", "11", ""]);
        let before = screen.look();
        assert_eq!((before.above, before.first), (8, 8));
        screen.scroll(3);
        let up = screen.look();
        assert_eq!((rows(&mut screen)[0].as_str(), up.scrolled, up.first, up.cursor), ("5", 3, 5, None));
        screen.scroll(-100);
        assert_eq!(*screen.look(), *before, "no further than the last line");
        screen.scroll(100);
        assert_eq!(rows(&mut screen)[0], "0");
        // As in the published terminal, what is new is in sight.
        screen.feed(b"12\r\n");
        let after = screen.look();
        assert_eq!((rows(&mut screen)[3].as_str(), after.scrolled), ("12", 0));
    }

    #[test]
    fn a_row_that_did_not_change_is_the_same_one() {
        let mut screen = TerminalScreen::new(20, 5);
        (0..5).for_each(|line| drop(screen.feed(format!("line {line}\r\n").as_bytes())));
        let before = screen.look();
        screen.feed(b"typed\r\n");
        let after = screen.look();
        assert!(Arc::ptr_eq(&before.lines[1], &after.lines[0]) && Arc::ptr_eq(&before.lines[3], &after.lines[2]));
        assert_eq!(after.lines[3].text(), "typed");
    }

    #[test]
    fn the_oldest_lines_go_and_the_others_keep_their_place() {
        let mut screen = TerminalScreen::new(20, 5);
        let lines: String = (0..TERMINAL_LINES + 20).map(|line| format!("{line}\r\n")).collect();
        screen.feed(lines.as_bytes());
        let shown = screen.look();
        assert_eq!((shown.above, shown.first), (TERMINAL_LINES, TERMINAL_LINES as u64 + 16));
        screen.select(TerminalSelect::Word(at(100, 0)));
        assert_eq!(screen.selected_text(), "100");
        screen.select(TerminalSelect::Word(at(3, 0)));
        assert_eq!(screen.selected_text(), "", "it is gone");
    }

    #[test]
    fn a_selection_is_the_text_between_two_places_and_stays_there() {
        let mut screen = TerminalScreen::new(20, 5);
        screen.feed("one two\r\n中文 x\r\nthree\r\n".as_bytes());
        screen.select(TerminalSelect::From(at(1, 3)));
        assert_eq!((screen.selected_text().as_str(), screen.look().selected.len()), ("", 0), "a press selects nothing");
        screen.select(TerminalSelect::To(at(0, 4)));
        assert_eq!(screen.selected_text(), "two\n中文", "backwards too");
        let ranges = [TerminalRange { row: 0, from: 4, until: 20 }, TerminalRange { row: 1, from: 0, until: 4 }];
        assert_eq!(screen.look().selected, ranges);
        (0..6).for_each(|_| drop(screen.feed(b"more\r\n")));
        assert_eq!((screen.selected_text().as_str(), screen.look().selected.len()), ("two\n中文", 0));

        screen.select(TerminalSelect::Row(at(1, 9)));
        assert_eq!(screen.selected_text(), "中文 x");
        screen.feed(b"\x1b[?1049h");
        assert_eq!(screen.selected_text(), "", "the other screen has none of it");
    }

    #[test]
    fn a_word_is_a_path_too_and_a_line_that_goes_on_is_one() {
        let mut screen = TerminalScreen::new(20, 5);
        screen.feed(b"see (src/main.rs:3) now\r\n");
        screen.select(TerminalSelect::Word(at(0, 9)));
        assert_eq!(screen.selected_text(), "src/main.rs");
        screen.select(TerminalSelect::Word(at(0, 4)));
        assert_eq!(screen.selected_text(), "", "a bracket is no word");
        screen.select(TerminalSelect::From(at(0, 0)));
        screen.select(TerminalSelect::To(at(1, 19)));
        assert_eq!(screen.selected_text(), "see (src/main.rs:3) now");
    }

    #[test]
    fn an_address_is_found_wherever_in_it_the_pointer_is() {
        let mut screen = TerminalScreen::new(20, 5);
        screen.feed(b"go HTTPS://example.com/a?b=1). http://\r\n");
        let link = Some("HTTPS://example.com/a?b=1");
        assert_eq!(screen.link_at(at(0, 3)).as_deref(), link);
        assert_eq!(screen.link_at(at(1, 6)).as_deref(), link, "it goes on in the next row");
        for (line, column) in [(0, 0), (1, 8), (1, 9), (1, 12), (3, 0)] {
            assert_eq!(screen.link_at(at(line, column)), None, "{line}:{column}");
        }
        for (said, is_link) in
            [("mailto:a@example.com", true), ("ssh://example.com/ab", false), ("tel:+8610123456", false)]
        {
            let mut screen = TerminalScreen::new(20, 5);
            screen.feed(said.as_bytes());
            assert_eq!(screen.link_at(at(0, 9)).as_deref(), is_link.then_some(said));
        }
    }

    #[test]
    fn another_size_keeps_what_was_written() {
        let mut screen = TerminalScreen::new(20, 5);
        (0..4).for_each(|line| drop(screen.feed(format!("{line}\r\n").as_bytes())));
        screen.resize(30, 3);
        let smaller = screen.look();
        assert_eq!((smaller.columns, smaller.rows, smaller.above), (30, 3, 2));
        assert_eq!(rows(&mut screen), ["2", "3", ""]);
        screen.resize(30, 5);
        assert_eq!(rows(&mut screen), ["0", "1", "2", "3", ""]);
        screen.resize(0, 0);
        assert_eq!((screen.look().columns, screen.look().rows), (1, 1));
    }
}
