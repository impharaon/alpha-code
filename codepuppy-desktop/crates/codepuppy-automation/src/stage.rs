//! Where one run is, and where to find what it left, for whoever looks at that run by itself.

use codepuppy_contracts::entities::{AutomationId, AutomationRunId, CanonicalDirectory, MessageId, SessionId};

use crate::{AutomationService, RunPhase, RunRecord, RunState};

/// What a run does now, or did when it was last heard of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStage {
    /// Nobody was asked to begin it yet.
    Prepares,
    /// It is being handed over.
    Submits,
    /// Whoever is to run it has it.
    Begins,
    Works,
    /// Tasks in the cloud it started go on, or what they made is on its way to it.
    AwaitsCloud,
    /// The user wants it to end.
    Stops,
    Over,
}

/// How far what a run left is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunRead {
    /// To be read as soon as the run is over.
    Unasked,
    Reading,
    Failed,
    /// Its prompt is not in the chat any more.
    Gone,
    Is {
        said: String,
        /// `None` for one that worked in no project.
        files: Option<Vec<String>>,
        unread: usize,
    },
}

/// What there is to say of what a run left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunLeft<'a> {
    /// There is nothing to look for: it goes on, or never began.
    Nothing,
    Reading,
    /// It cannot be read now. `kept` is what the record of a run that succeeded keeps of its answer: that of another one
    /// may be the raw words of an error.
    Unread {
        kept: Option<&'a str>,
    },
    /// Its prompt is not in the chat any more.
    Gone,
    Is {
        said: &'a str,
        /// `None` for one that worked in no project.
        files: Option<&'a [String]>,
        unread: usize,
    },
}

/// The run somebody looks at by itself. It stays that one whatever is asked for from there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSheet {
    run: AutomationRunId,
    left: RunRead,
    is_looked_at: bool,
    /// The newest run of its automation as another one was asked for from here.
    begun_after: Option<AutomationRunId>,
    is_copied: bool,
}

impl RunSheet {
    pub const fn new(run: AutomationRunId) -> Self {
        Self { run, left: RunRead::Unasked, is_looked_at: false, begun_after: None, is_copied: false }
    }

    pub const fn run(&self) -> &AutomationRunId {
        &self.run
    }

    /// What there is to say of what `run`, the one that is looked at, left.
    pub fn left<'a>(&'a self, run: &'a RunRecord) -> RunLeft<'a> {
        if run.left_in().is_none() {
            return RunLeft::Nothing;
        }
        match &self.left {
            RunRead::Unasked | RunRead::Reading => RunLeft::Reading,
            RunRead::Failed => {
                let has_succeeded = RunState::from(&run.phase) == RunState::Succeeded;
                RunLeft::Unread { kept: run.summary.as_deref().filter(|_| has_succeeded) }
            }
            RunRead::Gone => RunLeft::Gone,
            RunRead::Is { said, files, unread } => RunLeft::Is { said, files: files.as_deref(), unread: *unread },
        }
    }

    /// Where what `run` left is to be read now: it is over, and that was not asked for yet.
    pub fn to_read<'a>(
        &self,
        run: &'a RunRecord,
    ) -> Option<(&'a SessionId, &'a MessageId, Option<&'a CanonicalDirectory>)> {
        run.left_in().filter(|_| self.left == RunRead::Unasked && self.run == run.run_id)
    }

    pub fn reads(&mut self) {
        self.left = RunRead::Reading;
    }

    /// `None`: it could not be read.
    pub fn has_read(&mut self, left: Option<RunRead>) {
        self.left = left.unwrap_or(RunRead::Failed);
    }

    /// The user wants it read once more.
    pub fn read_again(&mut self) {
        self.left = RunRead::Unasked;
    }

    /// The user had it asked for again how the run ended.
    pub fn looked_at(&mut self) {
        self.is_looked_at = true;
    }

    pub const fn is_looked_at(&self) -> bool {
        self.is_looked_at
    }

    /// Another run was asked for while `newest` was the last one.
    pub fn asked_for_another(&mut self, newest: Option<AutomationRunId>) {
        self.begun_after = newest;
    }

    /// Whether the one asked for from here has begun, now that `newest` is the last one.
    pub fn has_another_begun(&self, newest: Option<&AutomationRunId>) -> bool {
        self.begun_after.is_some() && self.begun_after.as_ref() != newest
    }

    pub fn copied(&mut self) {
        self.is_copied = true;
    }

    pub const fn is_copied(&self) -> bool {
        self.is_copied
    }
}

impl AutomationService {
    /// The run of the automation `id` that began last on this computer.
    pub fn newest_run(&self, id: &AutomationId) -> Option<&AutomationRunId> {
        self.runs().iter().rev().find(|run| run.automation == *id).map(|run| &run.run_id)
    }
}

impl RunRecord {
    pub fn stage(&self) -> RunStage {
        match &self.phase {
            phase if phase.is_terminal() => RunStage::Over,
            _ if self.stop_wanted => RunStage::Stops,
            RunPhase::Queued | RunPhase::WaitsForEngine => RunStage::Prepares,
            RunPhase::PendingStage => RunStage::Submits,
            RunPhase::Staged => RunStage::Begins,
            _ if self.cloud_jobs.iter().any(|job| !job.state.is_terminal()) || self.waits_for_return() => {
                RunStage::AwaitsCloud
            }
            _ => RunStage::Works,
        }
    }

    /// Whether nobody could say so far what becomes of it: only then there is a reason to look again.
    pub fn is_unconfirmed(&self) -> bool {
        RunState::from(&self.phase) == RunState::Unknown
    }

    /// The prompt whose turn it was and the folder it worked in, once there is something to find there.
    pub fn left_in(&self) -> Option<(&SessionId, &MessageId, Option<&CanonicalDirectory>)> {
        let is_there = self.phase.is_terminal() && self.was_accepted;
        is_there.then_some((&self.staged.session_id, &self.staged.message_id, self.project.as_ref()))
    }
}
