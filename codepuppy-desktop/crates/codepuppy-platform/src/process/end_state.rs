//! What is known of something that was told to end.

/// Whether something that ran, or worked in the background, is over. It is handed on as it is to whoever decides what
/// may follow: what is not [`Ended`](Self::Ended) stays with the one that keeps it, and is looked at again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[must_use = "what has not ended is still somebody's to keep"]
pub enum EndState {
    /// Confirmed: nothing of it runs, or writes, any more.
    Ended,
    /// The system could not be asked, or did not say.
    Unknown,
    /// Something of it is still there.
    StillThere,
}

impl EndState {
    /// That of both together.
    pub fn and(self, other: Self) -> Self {
        self.max(other)
    }
}
