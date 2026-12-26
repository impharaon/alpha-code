//! Whether something may begin now: the one answer, for what nobody pressed for, for a message that waits and for an
//! engine that is to run. A job of the first kind has it given as it is handed over ([`Job::by_itself`]).
//!
//! [`Job::by_itself`]: super::receipts::Job::by_itself

use super::*;

/// Why nothing begins now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotNow {
    /// A clear removes what its [`ClearLevel`] covers: what would write that waits for its end.
    Clearing(ClearLevel),
    /// The application ends, and what begins now would be cut off. What changed until then is still written.
    Ending,
}

impl NotNow {
    /// Whether a job that begins by itself on `lane` writes into what this reason removes.
    /// A data clear empties the data root so every such write waits; a credentials clear removes only
    /// credentials, so only credential renewals wait and the user's text is always handed over.
    pub(super) const fn stops_by_itself(self, lane: LaneName) -> bool {
        match self {
            Self::Clearing(ClearLevel::Data) => true,
            Self::Clearing(ClearLevel::Credentials) => matches!(lane, LaneName::Renewal),
            Self::Ending => false,
        }
    }
}

impl HostCore {
    pub(super) fn may_begin(&self) -> Result<(), NotNow> {
        if let Some(level) = self.data_clear.running_level() {
            return Err(NotNow::Clearing(level));
        }
        if self.kernel.is_ending { Err(NotNow::Ending) } else { Ok(()) }
    }

    /// Whether the running engine still has a folder open that the user took back.
    /// Reads the existing `Aspect::Folders` state on `LazyEngine` without any new flag.
    pub(super) fn folder_taken_back(&self) -> bool {
        self.server.engine().is_some_and(|engine| engine.keeps_out_of_the_fence_of(self.server.generation()))
    }
}
