//! Permissions domain: approval receipts, tool policy, project trust, fences, egress and
//! computer-use policy. Design §4.3, R4.
//!
//! A persistent approval is written to the policy document first; only after that commit
//! succeeds is a single `once` reply sent to the engine, under the same request lock.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{ApprovalReceipt, ApprovalRequestId, ApprovalScope, PermissionFingerprint};
use codepuppy_contracts::primitives::{EpochFence, MutationFailure};
use codepuppy_contracts::storage::StorageFailure;

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub receipts: Vec<ApprovalReceipt>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Decide { request: ApprovalRequestId, fingerprint: PermissionFingerprint, scope: ApprovalScope, fence: EpochFence },
    Reject { request: ApprovalRequestId, fence: EpochFence },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the request facts changed after they were shown")]
    FingerprintMismatch,
    #[error("the decision belongs to an older account or engine generation")]
    StaleFence,
    #[error("the persistent approval could not be saved")]
    SaveFailed,
}

/// Policy persistence and the single engine reply.
pub trait Ports: Send + Sync {
    fn persist_policy(
        &self,
        scope: &ApprovalScope,
        fingerprint: &PermissionFingerprint,
    ) -> Result<(), MutationFailure<StorageFailure>>;
    fn reply_once(&self, request: &ApprovalRequestId, fence: &EpochFence) -> Result<(), MutationFailure<DomainError>>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_starts_without_receipts() {
        assert!(Snapshot::default().receipts.is_empty());
        assert_eq!(DomainError::SaveFailed.to_string(), "the persistent approval could not be saved");
    }
}
