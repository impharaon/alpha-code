//! What a terminal shows, as data: the rows that are in sight, the cursor and what is selected. The
//! workspace domain makes it of what the program wrote; the workspace page draws it.

use std::sync::Arc;

/// A colour as a program names it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TerminalColor {
    /// The terminal's own.
    #[default]
    Default,
    /// Of the 256 colours: the 16 of the palette, the cube and the greys.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// How a character is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TerminalLook {
    pub foreground: TerminalColor,
    pub background: TerminalColor,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    /// The two colours change places.
    pub inverse: bool,
}

/// Neighbouring cells of one look: any number of ASCII characters, or one other character alone, which
/// may take two columns or be drawn in another font and must not move what follows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalRun {
    pub column: u16,
    pub columns: u16,
    pub text: String,
    pub look: TerminalLook,
}

/// One row. Blank cells of the terminal's own look are left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalLine {
    pub runs: Vec<TerminalRun>,
    /// The line was longer than the screen is wide and goes on in the next row.
    pub wraps: bool,
}

impl TerminalLine {
    /// The row as text, without the blanks at its end.
    pub fn text(&self) -> String {
        let (mut text, mut column) = (String::new(), 0);
        for run in &self.runs {
            text.extend(std::iter::repeat_n(' ', usize::from(run.column.saturating_sub(column))));
            text.push_str(&run.text);
            column = run.column.saturating_add(run.columns);
        }
        text.truncate(text.trim_end().len());
        text
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Bar,
    Block,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalCursor {
    pub column: u16,
    pub row: u16,
    pub shape: CursorShape,
    pub blinks: bool,
}

/// A place in all a terminal keeps. `line` counts from the first line it had, so it stays the same while
/// lines arrive and go out of sight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TerminalPoint {
    pub line: u64,
    pub column: u16,
}

/// The columns `from..until` of a row in sight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalRange {
    pub row: u16,
    pub from: u16,
    pub until: u16,
}

/// What is in sight of one terminal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalView {
    pub columns: u16,
    pub rows: u16,
    /// Top to bottom. A row that did not change is the same `Arc` as before.
    pub lines: Vec<Arc<TerminalLine>>,
    /// The [`TerminalPoint::line`] of the first of them.
    pub first: u64,
    /// `None` while the program hides it or it is out of sight.
    pub cursor: Option<TerminalCursor>,
    pub selected: Vec<TerminalRange>,
    /// Lines kept above the screen.
    pub above: usize,
    /// How many of those are scrolled down into sight.
    pub scrolled: usize,
    /// The address under the pointer that a press can open.
    pub link: Vec<TerminalRange>,
}

impl TerminalView {
    /// The rows as text, without the empty ones at the end.
    pub fn text(&self) -> String {
        let mut text = String::new();
        for line in &self.lines {
            text.push_str(&line.text());
            if !line.wraps {
                text.push('\n');
            }
        }
        text.truncate(text.trim_end().len());
        text
    }
}
