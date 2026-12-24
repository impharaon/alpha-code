//! Changed files with their lines, as the published desktop reviews a turn (`session-rail/review`): a head
//! for every file, its changed blocks, and the unchanged runs between them folded. How they are drawn is in
//! `components/changes.rs`.

use std::sync::Arc;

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
            Self::Blocks { .. } | Self::Line(_) | Self::Pair(_, _) | Self::Fold { .. } => None,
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
}

impl DiffPress {
    /// The end of the key of what is pressed.
    pub const fn part(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Whole => "whole",
            Self::PreviousBlock => "previous",
            Self::NextBlock => "next",
        }
    }
}

/// Key of a part of the row at `index` of the [`Node::Diff`](crate::Node::Diff) keyed `key`.
pub fn diff_part_key(key: &str, index: usize, press: DiffPress) -> String {
    format!("{}:{}", list_item_key(key, index), press.part())
}

/// How many lines came and went, as the heads and the summary write it.
pub fn diff_count(additions: u32, deletions: u32) -> String {
    match (additions, deletions) {
        (0, 1..) => format!("−{deletions}"),
        (_, 0) => format!("+{additions}"),
        (_, _) => format!("+{additions} −{deletions}"),
    }
}
