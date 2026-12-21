//! Startup timeline milestones (E3). Records carry no free-form payload, so no credential,
//! header or environment value can reach the log through this contract.

use serde::{Deserialize, Serialize};

use crate::ports::MonotonicInstant;

/// The six startup milestones compared between old and native desktops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StartupMilestone {
    ProcessEntry,
    FirstFrame,
    InputReady,
    EngineHttpReady,
    ExtensionActivated,
    FirstMessageAdmitted,
}

impl StartupMilestone {
    pub const ALL: [StartupMilestone; 6] = [
        StartupMilestone::ProcessEntry,
        StartupMilestone::FirstFrame,
        StartupMilestone::InputReady,
        StartupMilestone::EngineHttpReady,
        StartupMilestone::ExtensionActivated,
        StartupMilestone::FirstMessageAdmitted,
    ];
}

/// One recorded milestone: sequence number and monotonic offset from process entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupTimelineRecord {
    pub seq: u32,
    pub milestone: StartupMilestone,
    pub elapsed_nanos: u64,
}

impl StartupTimelineRecord {
    pub const fn at(seq: u32, milestone: StartupMilestone, entry: MonotonicInstant, now: MonotonicInstant) -> Self {
        Self { seq, milestone, elapsed_nanos: now.saturating_elapsed_since(entry) }
    }
}
