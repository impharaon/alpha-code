//! What the user has in the middle of being written, as [`codepuppy_storage::Kept`] has it on this computer: read after
//! the first frame, and written behind the typing on the host lane, never by a frame. At most one write of a document is
//! on its way and the next takes all that was typed since, so fast typing writes no more often than the disk takes it.
//! What the disk did not take is written again after a moment, and what it did not give is looked at again.

use super::*;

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
    /// lane, which takes [none](super::receipts::Job::by_itself) while a clear empties the data root. What cannot be
    /// written stays due, and is only not there after a restart, which nobody is told.
    pub(super) fn store_kept(&mut self) -> bool {
        self.store_unsent() | self.store_unsaved() | self.store_folders()
    }
}
