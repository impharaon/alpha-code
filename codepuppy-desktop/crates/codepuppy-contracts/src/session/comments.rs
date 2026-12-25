//! A line of the changes of a turn that the user wrote a comment on. Whoever shows the changes says what the line
//! is, and the chat takes it along with the next message.

use crate::entities::MessageId;
use crate::primitives::Sha256Digest;

/// One side of the changes of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ChangeSide {
    /// As it was before the turn.
    Old,
    /// As it is after it.
    New,
}

/// A line as it stood in the changes when the user began to write about it. What the turn after makes of the file
/// does not change it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommentedLine {
    /// The file, by the path the changes name it with.
    pub path: String,
    pub side: ChangeSide,
    /// Its number on that side.
    pub line: u32,
    /// It came or went with the turn; otherwise it was there before and after.
    pub is_changed: bool,
    pub text: String,
    /// The changed block it belongs to, or the line itself, with a few lines around it, as a unified diff.
    pub excerpt: Option<String>,
    /// The message that opened the turn.
    pub turn: MessageId,
    /// The digest of the patch of the file.
    pub patch: Sha256Digest,
}

/// A comment that went with a message, as the message says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentComment {
    /// The file, by the path the changes named it with.
    pub path: String,
    pub line: u32,
    /// What stood on the line.
    pub text: String,
    pub note: String,
    /// It was about a turn or a file as they were not any more.
    pub is_outdated: bool,
}

/// One comment, for as long as it is there. No other one gets its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CommentId(pub u64);
