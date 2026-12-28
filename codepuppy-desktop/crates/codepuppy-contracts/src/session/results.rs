//! What a tool gave, as far as a step of an answer shows it. The session domain makes it, without a secret in it, and
//! the page draws it as it is.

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
}
