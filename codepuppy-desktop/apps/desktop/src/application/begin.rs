//! Whether something may begin now: the one answer, for what nobody pressed for, for a message that waits and for an
//! engine that is to run. A job of the first kind has it given as it is handed over ([`Job::by_itself`]).
//!
//! [`Job::by_itself`]: super::receipts::Job::by_itself

use super::*;

/// Why nothing begins now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotNow {
    /// A clear empties the data root. What would write there, or run on what is removed, waits for its end.
    Clearing,
    /// The application ends, and what begins now would be cut off. What changed until then is still written.
    Ending,
}

impl HostCore {
    pub(super) fn may_begin(&self) -> Result<(), NotNow> {
        if self.data_clear.is_running() {
            return Err(NotNow::Clearing);
        }
        if self.kernel.is_ending { Err(NotNow::Ending) } else { Ok(()) }
    }

    /// Whether the running engine still has a folder open that the user took back.
    /// Reads the existing `Aspect::Folders` state on `LazyEngine` without any new flag.
    pub(super) fn folder_taken_back(&self) -> bool {
        self.server.engine().is_some_and(|engine| engine.has_a_folder_taken_back_in(self.server.generation()))
    }
}
