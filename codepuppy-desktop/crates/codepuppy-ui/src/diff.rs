//! Changed files with their lines, as the published desktop reviews a turn (`session-rail/review`): a head
//! for every file, its changed blocks, and the unchanged runs between them folded. How they are drawn is in
//! `components/changes.rs`.

use std::sync::Arc;

use codepuppy_contracts::session::ChangeSide;

use crate::render::list_item_key;

/// One row of a [`Node::Diff`](crate::Node::Diff).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffRow {
    File(DiffFile),
    /// Which of the changed blocks of the file above was gone to last, and the ways to the next ones.
    Blocks {
        at: usize,
        count: usize,
    },
    Line(DiffLine),
    /// The same place before and after, side by side.
    Pair(Option<DiffLine>, Option<DiffLine>),
    /// The notes of the diff at these places, about the line above.
    Notes(Vec<usize>),
    /// The same under a pair: about what was before, and about what is there now.
    PairNotes([Vec<usize>; 2]),
    /// `count` unchanged lines that are not shown.
    Fold {
        count: usize,
        opens: bool,
    },
    /// Why the file above has no lines here.
    Note {
        message: &'static str,
    },
}

impl DiffRow {
    /// The message key the row shows, when it is one the row was given.
    pub(crate) const fn message_key(&self) -> Option<&'static str> {
        match self {
            Self::File(file) => file.kind,
            Self::Note { message } => Some(message),
            Self::Blocks { .. }
            | Self::Line(_)
            | Self::Pair(_, _)
            | Self::Notes(_)
            | Self::PairNotes(_)
            | Self::Fold { .. } => None,
        }
    }
}

/// The head of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffFile {
    /// The folder with its last separator, or nothing.
    pub folder: Arc<str>,
    pub name: Arc<str>,
    /// What happened to the file, when that is not just a change of its lines.
    pub kind: Option<&'static str>,
    pub additions: u32,
    pub deletions: u32,
    pub open: bool,
    /// There is a file to be looked at as a whole.
    pub whole: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineTint,
    /// Its number on its side.
    pub number: Option<u32>,
    pub text: Arc<str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffLineTint {
    Same,
    Added,
    Removed,
}

/// What was pressed on a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffPress {
    /// The head of a file, or a fold.
    Open,
    /// The whole file.
    Whole,
    PreviousBlock,
    NextBlock,
    /// A comment on the line, as it was or as it is.
    Comment(ChangeSide),
}

impl DiffPress {
    /// The end of the key of what is pressed.
    pub const fn part(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Whole => "whole",
            Self::PreviousBlock => "previous",
            Self::NextBlock => "next",
            Self::Comment(ChangeSide::Old) => "comment-old",
            Self::Comment(ChangeSide::New) => "comment",
        }
    }
}

/// Key of a part of the row at `index` of the [`Node::Diff`](crate::Node::Diff) keyed `key`.
pub fn diff_part_key(key: &str, index: usize, press: DiffPress) -> String {
    format!("{}:{}", list_item_key(key, index), press.part())
}

/// Keys of the piece that the lines of a file from the row at `start` on are, and of the list in it.
pub(crate) fn diff_lines_keys(key: &str, start: usize) -> [String; 2] {
    [format!("{key}:lines{start}"), format!("{key}:text{start}")]
}

/// The way to the line in the row at `index`, to scroll to: through what it is in with the others from the row at
/// `start` on. The lines of a piece far from the view are not there yet, and a key of its own finds none of them.
pub fn diff_line_path(key: &str, start: usize, index: usize) -> String {
    let [piece, list] = diff_lines_keys(key, start);
    format!("{piece}/{list}/{}", list_item_key(key, index))
}

/// How many lines came and went, as the heads and the summary write it.
pub fn diff_count(additions: u32, deletions: u32) -> String {
    match (additions, deletions) {
        (0, 1..) => format!("−{deletions}"),
        (_, 0) => format!("+{additions}"),
        (_, _) => format!("+{additions} −{deletions}"),
    }
}
