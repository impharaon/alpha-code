//! What the user has in the middle of being written, on this computer: read once after the first frame, and written
//! behind the typing on the host lane, never by a frame. At most one write of a document is on its way and the next
//! takes all that was typed since, so fast typing writes no more often than the disk takes it. What the disk did not
//! take is written again after a moment.

use codepuppy_contracts::ports::MonotonicInstant;

use super::*;

/// How long nothing is written after a write that went wrong.
const WRITE_AGAIN_NANOS: u64 = 5_000_000_000;

/// How a document stands on the disk.
pub(super) struct Kept<D> {
    /// What was read there or is written there for certain; `None` while nobody knows what is there.
    stored: Option<D>,
    /// Nothing is written before it is known what earlier runs kept.
    is_read: bool,
    /// How many writes are on their way.
    writes: usize,
    /// When the write that went wrong last was asked for.
    failed: Option<MonotonicInstant>,
}

impl<D> Default for Kept<D> {
    fn default() -> Self {
        Self { stored: None, is_read: false, writes: 0, failed: None }
    }
}

impl<D> Kept<D> {
    /// The disk has `document`.
    pub(super) fn known(&mut self, document: D) {
        (self.is_read, self.stored) = (true, Some(document));
    }

    /// The data root may have been emptied or not: what is known is written again.
    pub(super) fn is_uncertain(&mut self) {
        self.stored = None;
    }

    /// The next write waits for nothing.
    pub(super) fn is_due(&mut self) {
        self.failed = None;
    }

    /// Whether a write is to begin at `now`. `is_current` says of the document on the disk that nothing changed since.
    pub(super) fn is_to_write(&self, now: MonotonicInstant, is_current: impl FnOnce(&D) -> bool) -> bool {
        let rests = self.failed.is_some_and(|failed| now.saturating_elapsed_since(failed) < WRITE_AGAIN_NANOS);
        self.is_read && self.writes == 0 && !rests && !self.stored.as_ref().is_some_and(is_current)
    }

    /// A write is on its way.
    pub(super) fn begins(&mut self) {
        self.writes += 1;
    }

    /// The write that was asked for at `begun` ended: the disk has `document`, or `None` when it went wrong.
    pub(super) fn ended(&mut self, begun: MonotonicInstant, document: Option<D>) {
        self.not_begun();
        self.failed = document.is_none().then_some(begun);
        self.stored = document;
    }

    /// The write never began.
    pub(super) const fn not_begun(&mut self) {
        self.writes = self.writes.saturating_sub(1);
    }

    /// Whether the disk has `current` and stays with it: no write of another state is on its way.
    pub(super) fn has_stored(&self, current: &D) -> bool
    where
        D: PartialEq,
    {
        self.is_read && self.writes == 0 && self.stored.as_ref() == Some(current)
    }
}

impl HostCore {
    /// Reads what earlier runs kept of messages and of files.
    pub(super) fn read_kept(&mut self) -> Result<(), TaskSubmitError> {
        self.read_unsent()?;
        self.read_unsaved()
    }

    /// The next write waits for nothing: there may be no later one.
    pub(super) fn kept_is_due(&mut self) {
        self.conversation.unsent_is_due();
        self.workspace.unsaved_is_due();
    }

    /// Has what changed since the last write written, unless one is on its way. Returns whether it handed one to the
    /// lane, which takes [none](super::receipts::Job::by_itself) while a clear empties the data root. What cannot be written stays due, and is only not there after a
    /// restart, which nobody is told.
    pub(super) fn store_kept(&mut self) -> bool {
        self.store_unsent() | self.store_unsaved() | self.store_folders()
    }
}
