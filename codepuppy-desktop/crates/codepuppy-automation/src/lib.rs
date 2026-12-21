//! Automation domain: local schedules, catch-up after sleep and two-phase
//! `queue -> steer` admission (writer `local-schedule`). Design §4.5.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{AutomationId, AutomationRunId, StagedPromptRef};
use codepuppy_contracts::primitives::UtcTimestamp;

/// One scheduled automation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule {
    pub id: AutomationId,
    pub enabled: bool,
    pub next_due: Option<UtcTimestamp>,
}

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub schedules: Vec<Schedule>,
    pub staged: Vec<StagedPromptRef>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    SetEnabled { id: AutomationId, enabled: bool },
    Tick { now: UtcTimestamp },
    RunSettled { run: AutomationRunId },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the automation does not exist")]
    UnknownAutomation,
}

/// Staging and steering of automation prompts in the engine.
pub trait Ports: Send + Sync {
    fn stage(&self, automation: &AutomationId) -> Result<StagedPromptRef, DomainError>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_starts_without_schedules() {
        assert!(Snapshot::default().schedules.is_empty());
    }
}
