//! The measures of the released client for a text in Markdown.

use super::blocks::{BOLD, LINE};
use crate::theme::Typography;
use crate::tokens::{leading, tracking, weight};

/// The room above and under a block.
#[derive(Clone, Copy)]
pub(super) enum Room {
    Points(f32, f32),
    /// In sizes of the text around.
    Ems(f32, f32),
    /// Sizes of the text above, points under.
    Mixed(f32, f32),
}

pub(super) struct Heading {
    /// Its size where the text has this one.
    pub size: fn(&Typography, f32) -> f32,
    pub weight: f32,
    /// The height of its line and the room between its letters, in its size.
    pub line: f32,
    pub tracking: f32,
    pub room: Room,
    /// A line stands that far under its words.
    pub underline: Option<f32>,
    /// It stands back behind the words around.
    pub is_quiet: bool,
}

pub(super) struct Measures {
    pub size: fn(&Typography) -> f32,
    /// It stands back behind the words around.
    pub is_quiet: bool,
    /// The height of a line, in sizes of the text.
    pub line: f32,
    /// The size of code in a line, in sizes of the words around; otherwise that of small text.
    pub code: Option<f32>,
    pub paragraph: Room,
    pub headings: [Heading; 6],
    /// How far the words of an item stand in at least, and the room between two items.
    pub indent: f32,
    pub item: f32,
    /// Of a list, and of one in a list.
    pub lists: [Room; 2],
    pub quote: Room,
    /// A quote is grey beside a bar and keeps the room its words ask for, instead of standing in at both
    /// sides.
    pub has_bars: bool,
    /// The size of the words of a note, and whether its last paragraph asks for no room.
    pub note: fn(&Typography) -> f32,
    pub is_note_tight: bool,
    pub code_block: Room,
    /// Over code stands its language beside the button that copies it.
    pub has_code_head: bool,
    pub table: Room,
    /// A table is as wide as the text, its columns stand at the sides the text gives them, and its head is
    /// small, grey and never broken.
    pub is_table_wide: bool,
    /// The room at the sides of a cell, and above and under its words.
    pub cell: [f32; 2],
    pub rule: Room,
}

const fn of_answer(size: fn(&Typography, f32) -> f32) -> Heading {
    Heading {
        size,
        weight: weight::SEMIBOLD,
        line: leading::TIGHT,
        tracking: tracking::TIGHT,
        room: Room::Points(0.0, 0.0),
        underline: None,
        is_quiet: false,
    }
}

/// The styles of a browser with what `.a-tl-md-engine` changes in them (`session-timeline.css`).
pub(super) const ANSWER: Measures = {
    const fn small(size: fn(&Typography, f32) -> f32, room: f32) -> Heading {
        Heading { weight: BOLD, line: LINE, tracking: 0.0, room: Room::Ems(room, room), ..of_answer(size) }
    }
    Measures {
        size: |scale| scale.body,
        is_quiet: false,
        line: LINE,
        code: None,
        paragraph: Room::Mixed(1.0, 10.0),
        headings: [
            of_answer(|_, em| em * 2.0),
            of_answer(|_, em| em * 1.5),
            of_answer(|_, em| em * 1.17),
            of_answer(|_, em| em),
            small(|_, em| em * 0.83, 0.83 * 1.67),
            small(|_, em| em * 0.67, 0.67 * 2.33),
        ],
        indent: 40.0,
        item: 0.0,
        lists: [Room::Ems(1.0, 1.0), Room::Points(0.0, 0.0)],
        quote: Room::Ems(1.0, 1.0),
        has_bars: false,
        note: |scale| scale.body,
        is_note_tight: false,
        code_block: Room::Points(0.0, 10.0),
        has_code_head: false,
        table: Room::Points(0.0, 10.0),
        is_table_wide: false,
        cell: [10.0, 6.0],
        rule: Room::Ems(0.5, 0.5),
    }
};

/// What stands back behind an answer: what was said between two steps, what a shortened history keeps.
pub(super) const QUIET: Measures = Measures {
    size: |scale| scale.small,
    is_quiet: true,
    line: leading::NORMAL,
    paragraph: Room::Ems(1.0, 1.0),
    ..ANSWER
};

/// `.ui-prose` (`design-system/components.css`). Of its headings the first four ask for no room and have the
/// lines and letters of an answer: `.a-ui` (`base.css`) is read after it and says so.
pub(super) const FILE: Measures = {
    const LINE: f32 = 1.75;
    const fn small() -> Heading {
        let room = Room::Points(16.0, 4.0);
        Heading { line: LINE, tracking: 0.0, room, is_quiet: true, ..of_answer(|scale, _| scale.label) }
    }
    const APART: Room = Room::Points(4.0, 16.0);
    Measures {
        size: |scale| scale.body,
        is_quiet: false,
        line: LINE,
        code: Some(0.88),
        paragraph: Room::Points(0.0, 12.0),
        headings: [
            of_answer(|_, _| 22.0),
            Heading { underline: Some(6.0), ..of_answer(|scale, _| scale.title) },
            of_answer(|scale, _| scale.body),
            of_answer(|scale, _| scale.label),
            small(),
            small(),
        ],
        indent: 22.0,
        item: 4.0,
        lists: [Room::Points(0.0, 12.0); 2],
        quote: APART,
        has_bars: true,
        note: |scale| scale.small,
        is_note_tight: true,
        code_block: APART,
        has_code_head: true,
        table: APART,
        is_table_wide: true,
        cell: [12.0, 7.0],
        rule: Room::Points(24.0, 24.0),
    }
};
