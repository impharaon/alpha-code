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
