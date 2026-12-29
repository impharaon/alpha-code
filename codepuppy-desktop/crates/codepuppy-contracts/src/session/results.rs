//! What a tool gave, as far as a step of an answer shows it. The session domain makes it, without a secret in it, and
//! the page draws it as it is.

use std::ops::Range;
use std::sync::Arc;

/// Something long. Its first parts show at once, the others when the user asks for them.
#[derive(Debug, PartialEq, Eq)]
pub struct Excerpt<T: ?Sized> {
    pub all: Arc<T>,
    /// How much of it shows at once: bytes of a text, rows of a list.
    pub first: usize,
    /// There was even more, which is not kept.
    pub is_cut: bool,
}

impl<T> Excerpt<[T]> {
    /// What shows at once.
    pub fn first(&self) -> &[T] {
        self.all.get(..self.first).unwrap_or(&self.all)
    }
}

impl<T: ?Sized> Clone for Excerpt<T> {
    fn clone(&self) -> Self {
        Self { all: Arc::clone(&self.all), first: self.first, is_cut: self.is_cut }
    }
}

impl Excerpt<str> {
    pub fn is_empty(&self) -> bool {
        self.all.is_empty() && !self.is_cut
    }

    /// What shows at once.
    pub fn first(&self) -> &str {
        self.all.get(..self.first).unwrap_or(&self.all)
    }
}

/// A short text shows as a whole.
impl From<&str> for Excerpt<str> {
    fn from(text: &str) -> Self {
        Self { all: Arc::from(text), first: text.len(), is_cut: false }
    }
}

/// What a tool of ours gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepResult {
    /// What a command wrote, and the code it ended with if it did.
    Wrote { text: Excerpt<str>, exit: Option<i64> },
    /// What was changed in a file, and how many lines came and went. `rows` is not there when that is too much.
    Changed { rows: Option<Excerpt<[ChangedRow]>>, added: u32, removed: u32 },
    /// The file that was written, and how many lines it has as far as it was read.
    Written { path: String, text: Excerpt<str>, lines: usize },
    /// The files that were changed together, found, or are in the folder that was read.
    Files(Excerpt<[StepFile]>),
    /// Lines that were found, under the file each is in.
    Lines(Excerpt<[FoundLine]>),
    /// Pages of the web that were found.
    Pages(Excerpt<[FoundPage]>),
    /// The tasks the assistant plans to do for the chat, all of them.
    Tasks(Arc<[PlannedTask]>),
    /// What the user was asked, all of it, and what they answered.
    Answers(Arc<[AnsweredQuestion]>),
    /// Files it gave beside its words.
    Given(Arc<[GivenFile]>),
}

/// A file a call gave beside its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GivenFile {
    /// Where it stands in what the call answered.
    pub index: usize,
    pub name: String,
    pub from: GivenFrom,
}

/// Who has a file a call gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GivenFrom {
    /// The call itself, as this media type.
    Call { mime: String },
    /// It is saved with the files of the task `run` of the cloud, which calls it `id`.
    Task { run: String, id: Option<String> },
}

/// A question the assistant asked, once the user answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnsweredQuestion {
    pub question: String,
    /// What there was to choose, and whether the user chose it.
    pub options: Vec<(String, bool)>,
    /// What the user wrote that was none of these.
    pub own: Vec<String>,
}

impl AnsweredQuestion {
    /// All the user answered.
    pub fn answers(&self) -> impl Iterator<Item = &str> {
        let chosen = self.options.iter().filter(|(_, is_chosen)| *is_chosen).map(|(words, _)| words);
        chosen.chain(&self.own).map(String::as_str)
    }
}

/// A task the assistant plans to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedTask {
    pub words: String,
    pub state: TaskState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TaskState {
    Waits,
    Now,
    Done,
    Dropped,
}

impl TaskState {
    /// Whether nothing is to be done for it any more.
    pub const fn is_over(self) -> bool {
        matches!(self, Self::Done | Self::Dropped)
    }
}

/// A row of what was found in files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FoundLine {
    /// The rows after it are of this file.
    File(String),
    /// A line with its number, and where in it stands what was looked for.
    Line { number: u32, text: Arc<str>, hits: Vec<Range<usize>> },
}

/// A page of the web a search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundPage {
    /// Where it opens.
    pub url: String,
    pub title: Option<String>,
    /// Its address as it is shown, without what follows a `?`, and whose it is.
    pub address: String,
    pub host: String,
}

/// A row of a file before and after a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangedRow {
    /// With its number before and after. A line that came or went has only one of them.
    Line { change: LineChange, old: Option<u32>, new: Option<u32>, text: Arc<str> },
    /// Lines nobody changed are left out here.
    Gap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineChange {
    Same,
    Added,
    Removed,
}

/// A file a tool names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepFile {
    pub path: String,
    /// What became of it, and how many lines came and went.
    pub fate: Option<(FileFate, u32, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileFate {
    Added,
    Modified,
    Deleted,
}
