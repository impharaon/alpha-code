//! Cloud domain: direct HTTP cloud requests, reconciliation, video recovery and chat
//! archive moderation (writers `cloud-reconciliation`, `video-cloud-recovery`,
//! `chat-archive-moderation`). It owns the cloud state directory alone. Design §4.5.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{AccountEpoch, CloudJobId, RequestId};
use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};

/// A job accepted by the cloud and not yet settled locally.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingJob {
    pub job: CloudJobId,
    pub request: RequestId,
    pub epoch: AccountEpoch,
    pub accepted_at: UtcTimestamp,
}

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub pending: Vec<PendingJob>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    JobAccepted(PendingJob),
    Reconcile { job: CloudJobId },
    AccountChanged(AccountEpoch),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the cloud request was refused")]
    Refused,
    #[error("the account changed while the cloud request was in flight")]
    StaleEpoch,
}

/// Server-side state of a cloud job as last observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// Cloud transport and cloud state storage.
pub trait Ports: Send + Sync {
    fn job_state(&self, job: &CloudJobId) -> Result<JobState, MutationFailure<DomainError>>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_starts_without_pending_jobs() {
        assert!(Snapshot::default().pending.is_empty());
    }
}
