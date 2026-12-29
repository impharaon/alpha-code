//! The rows of a terminal in another width, as the published terminal cuts them: a line that went on in the next row is
//! one line again, and where the program ended a line it ends. What comes out is what a screen of the new width has to be
//! given to show it.

use std::fmt::Write as _;

use codepuppy_contracts::terminal::{TerminalColor, TerminalLine, TerminalLook};

use crate::terminal::pieces;

/// Stands in the last column of a row whose next character takes two columns and so went to the next row. It is no
/// character (Unicode 23.7 keeps it for the inside of a program), so nothing a program writes is taken for it.
pub(crate) const SPARE: char = '\u{fdd0}';

/// A cell: how many rows are above it, and its column, which is behind the last one when the row is full.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Place {
    pub(crate) row: usize,
    pub(crate) column: u16,
}

/// A place whose cell is to be found again.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark {
    from: Place,
    /// The program goes on writing there: it has a cell of its own, also behind the end of a line.
    is_cursor: bool,
    to: Option<Place>,
}

impl Mark {
    pub(crate) const fn at(from: Place) -> Self {
        Self { from, is_cursor: false, to: None }
    }

    pub(crate) const fn cursor(from: Place) -> Self {
        Self { from, is_cursor: true, to: None }
    }
}

/// Rows that are cut anew for `columns`.
#[derive(Debug)]
pub(crate) struct Rewrap<const MARKS: usize> {
    columns: u16,
    marks: [Mark; MARKS],
    /// Rows taken so far.
    taken: usize,
    text: String,
    look: TerminalLook,
    /// Where the next character goes.
    next: Place,
    /// The last row taken ended its line.
    has_ended: bool,
}

impl<const MARKS: usize> Rewrap<MARKS> {
    pub(crate) fn new(columns: u16, marks: [Mark; MARKS]) -> Self {
        let (text, look, next) = (String::new(), TerminalLook::default(), Place::default());
        Self { columns, marks, taken: 0, text, look, next, has_ended: false }
    }

    /// Takes the next row.
    pub(crate) fn take(&mut self, line: &TerminalLine) {
        if std::mem::replace(&mut self.has_ended, !line.wraps) {
            self.end_line();
        }
        let mut column = 0;
        for piece in pieces(line) {
            self.leave_blank(&mut column, piece.column);
            let at = self.put(piece.text, piece.columns, piece.look);
            self.found(column..=piece.last(), at);
            column = piece.last() + 1;
        }
        let (row, next) = (self.taken, self.next);
        let behind = |mark: &&mut Mark| mark.to.is_none() && mark.from.row == row;
        if line.wraps {
            // What is behind the last character is at the first of the next row.
            self.marks.iter_mut().filter(behind).for_each(|mark| mark.from = Place { row: row + 1, column: 0 });
        } else {
            self.marks.iter_mut().filter(behind).filter(|mark| !mark.is_cursor).for_each(|mark| mark.to = Some(next));
            if let Some(cursor) = self.marks.iter_mut().find(|mark| behind(mark)).map(|mark| mark.from.column) {
                self.leave_blank(&mut column, cursor);
                let at = self.put(" ", 1, TerminalLook::default());
                self.found(cursor..=cursor, at);
            }
        }
        self.taken += 1;
    }

    /// Ends with `empty` rows, and returns the text, how many rows it takes, and where the marks are in them.
    pub(crate) fn end(mut self, empty: usize) -> (String, usize, [Place; MARKS]) {
        (0..empty).for_each(|_| self.end_line());
        let places = self.places();
        (self.text, self.next.row + 1, places)
    }

    /// Where the marks are. One in a row that was not taken is as far behind the last row as it was.
    pub(crate) fn places(&self) -> [Place; MARKS] {
        let last = self.next.row;
        self.marks.map(|Mark { from, to, .. }| {
            to.unwrap_or(Place { row: last + (from.row + 1).saturating_sub(self.taken), column: from.column })
        })
    }

    /// How many rows are above the last one.
    pub(crate) const fn last_row(&self) -> usize {
        self.next.row
    }

    fn end_line(&mut self) {
        self.text.push_str("\r\n");
        self.next = Place { row: self.next.row + 1, column: 0 };
    }

    /// Goes from `column` of the row that is taken to `until`.
    fn leave_blank(&mut self, column: &mut u16, until: u16) {
        for blank in *column..until {
            let at = self.put(" ", 1, TerminalLook::default());
            self.found(blank..=blank, at);
        }
        *column = until.max(*column);
    }

    /// The cells `columns` of the row that is taken are at `to`.
    fn found(&mut self, columns: std::ops::RangeInclusive<u16>, to: Place) {
        let row = self.taken;
        let is_it = |mark: &&mut Mark| mark.from.row == row && columns.contains(&mark.from.column);
        self.marks.iter_mut().filter(is_it).for_each(|mark| mark.to = Some(to));
    }

    /// Writes a character that takes `columns`, and says where it is.
    fn put(&mut self, character: &str, columns: u16, look: TerminalLook) -> Place {
        if self.next.column + columns > self.columns {
            if self.next.column < self.columns {
                self.text.push(SPARE);
            }
            self.next = Place { row: self.next.row + 1, column: 0 };
        }
        if std::mem::replace(&mut self.look, look) != look {
            write_look(&mut self.text, look);
        }
        self.text.push_str(character);
        let at = self.next;
        self.next.column += columns;
        at
    }
}

/// What makes a terminal write in `look`.
pub(crate) fn write_look(text: &mut String, look: TerminalLook) {
    text.push_str("\x1b[0");
    let marks = [(look.bold, 1), (look.dim, 2), (look.italic, 3), (look.underline, 4), (look.inverse, 7)];
    for (_, code) in marks.into_iter().filter(|(is_on, _)| *is_on) {
        write!(text, ";{code}").ok();
    }
    for (color, of) in [(look.foreground, 38), (look.background, 48)] {
        match color {
            TerminalColor::Default => Ok(()),
            TerminalColor::Indexed(index) => write!(text, ";{of};5;{index}"),
            TerminalColor::Rgb(red, green, blue) => write!(text, ";{of};2;{red};{green};{blue}"),
        }
        .ok();
    }
    text.push('m');
}

/// What makes a terminal go to `place` of its screen.
pub(crate) fn write_place(text: &mut String, place: Place) {
    write!(text, "\x1b[{};{}H", place.row + 1, place.column + 1).ok();
}
