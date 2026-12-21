//! Permissions domain: approval receipts, tool policy, project trust, fences, egress and
//! computer-use policy. Design §4.3, R4.
//!
//! A persistent approval is written to the policy document first; only after that commit
//! succeeds is a single `once` reply sent to the engine, under the same request lock
//! ([`PermissionsService`] is a single writer: every decision runs to its end before the next).
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{
    ApprovalReceipt, ApprovalRequestId, ApprovalScope, DecisionId, PermissionFingerprint,
};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{EpochFence, MutationFailure};
use codepuppy_contracts::storage::StorageFailure;

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub receipts: Vec<ApprovalReceipt>,
    /// Requests shown to the user and not yet decided, with the fingerprint they were shown with.
    pub pending: BTreeMap<ApprovalRequestId, PermissionFingerprint>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// The engine asked for approval; the user is shown facts with this fingerprint.
    Asked {
        request: ApprovalRequestId,
        fingerprint: PermissionFingerprint,
        fence: EpochFence,
    },
    Decide {
        request: ApprovalRequestId,
        /// Minted once per user decision; a replay with the same id is idempotent.
        decision: DecisionId,
        fingerprint: PermissionFingerprint,
        scope: ApprovalScope,
        fence: EpochFence,
    },
    Reject {
        request: ApprovalRequestId,
        fence: EpochFence,
    },
    /// The account epoch, engine generation or workspace changed.
    FenceAdvanced(EpochFence),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the request facts changed after they were shown")]
    FingerprintMismatch,
    #[error("the decision belongs to an older account or engine generation")]
    StaleFence,
    #[error("the persistent approval could not be saved")]
    SaveFailed,
    #[error("no pending approval request has this id")]
    UnknownRequest,
    #[error("the engine refused the reply")]
    ReplyRefused,
    #[error("the engine reply was sent but its arrival is not confirmed")]
    ReplyUnconfirmed,
}

/// Policy persistence and the engine replies.
pub trait Ports: Send + Sync {
    fn persist_policy(
        &self,
        scope: &ApprovalScope,
        fingerprint: &PermissionFingerprint,
    ) -> Result<(), MutationFailure<StorageFailure>>;
    /// The single `once` reply. A persistent scope never reaches the engine as `always`.
    fn reply_once(&self, request: &ApprovalRequestId, fence: &EpochFence) -> Result<(), MutationFailure<DomainError>>;
    fn reply_reject(&self, request: &ApprovalRequestId, fence: &EpochFence)
    -> Result<(), MutationFailure<DomainError>>;
}

/// Scopes that outlive the engine process and therefore go to the policy document first.
/// `Session` is held by the engine for the running session only and is not persisted here.
pub const fn is_persistent(scope: &ApprovalScope) -> bool {
    matches!(scope, ApprovalScope::Project { .. } | ApprovalScope::User)
}

fn reply_error(failure: MutationFailure<DomainError>) -> DomainError {
    match failure {
        MutationFailure::Definite { .. } => DomainError::ReplyRefused,
        MutationFailure::Ambiguous { .. } => DomainError::ReplyUnconfirmed,
    }
}

/// The single writer of approval decisions for one application instance.
#[derive(Clone, Debug)]
pub struct PermissionsService {
    fence: EpochFence,
    snapshot: Snapshot,
}

impl PermissionsService {
    pub fn new(fence: EpochFence) -> Self {
        Self { fence, snapshot: Snapshot::default() }
    }

    pub const fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub const fn fence(&self) -> &EpochFence {
        &self.fence
    }

    fn receipt_of(&self, request: &ApprovalRequestId, decision: &DecisionId) -> Option<&ApprovalReceipt> {
        self.snapshot.receipts.iter().find(|receipt| &receipt.request_id == request && &receipt.decision_id == decision)
    }

    /// Runs one command. `Decide` returns its receipt (an earlier one on replay).
    pub fn handle(
        &mut self,
        command: Command,
        ports: &dyn Ports,
        clock: &dyn ClockPort,
    ) -> Result<Option<ApprovalReceipt>, DomainError> {
        match command {
            Command::Asked { request, fingerprint, fence } => {
                if !fence.admits(&self.fence) {
                    return Err(DomainError::StaleFence);
                }
                self.snapshot.pending.insert(request, fingerprint);
                Ok(None)
            }
            Command::Decide { request, decision, fingerprint, scope, fence } => {
                self.decide(&request, &decision, &fingerprint, &scope, &fence, ports, clock).map(Some)
            }
            Command::Reject { request, fence } => {
                self.reject(&request, &fence, ports)?;
                Ok(None)
            }
            Command::FenceAdvanced(fence) => {
                if fence != self.fence {
                    // Requests shown under the previous identity can no longer be decided.
                    self.snapshot.pending.clear();
                    self.fence = fence;
                }
                Ok(None)
            }
        }
    }

    /// Decides one request: idempotent replay first, then fence and fingerprint checks, then
    /// "persist policy first, then exactly one `once` reply".
    #[allow(clippy::too_many_arguments, reason = "one decision is these facts together")]
    pub fn decide(
        &mut self,
        request: &ApprovalRequestId,
        decision: &DecisionId,
        fingerprint: &PermissionFingerprint,
        scope: &ApprovalScope,
        fence: &EpochFence,
        ports: &dyn Ports,
        clock: &dyn ClockPort,
    ) -> Result<ApprovalReceipt, DomainError> {
        if let Some(receipt) = self.receipt_of(request, decision) {
            return Ok(receipt.clone());
        }
        if !fence.admits(&self.fence) {
            return Err(DomainError::StaleFence);
        }
        match self.snapshot.pending.get(request) {
            None => return Err(DomainError::UnknownRequest),
            Some(shown) if shown != fingerprint => return Err(DomainError::FingerprintMismatch),
            Some(_) => {}
        }
        if is_persistent(scope) && ports.persist_policy(scope, fingerprint).is_err() {
            // Whether the failure is definite or ambiguous, the engine is not released: a
            // retry re-persists the same policy before the single reply.
            return Err(DomainError::SaveFailed);
        }
        ports.reply_once(request, fence).map_err(reply_error)?;
        let receipt = ApprovalReceipt {
            decision_id: decision.clone(),
            request_id: request.clone(),
            fingerprint: *fingerprint,
            scope: scope.clone(),
            decided_at: clock.now_utc(),
            fence: fence.clone(),
        };
        self.snapshot.pending.remove(request);
        self.snapshot.receipts.push(receipt.clone());
        Ok(receipt)
    }

    fn reject(
        &mut self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
        ports: &dyn Ports,
    ) -> Result<(), DomainError> {
        if !fence.admits(&self.fence) {
            return Err(DomainError::StaleFence);
        }
        if !self.snapshot.pending.contains_key(request) {
            return Err(DomainError::UnknownRequest);
        }
        ports.reply_reject(request, fence).map_err(reply_error)?;
        self.snapshot.pending.remove(request);
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
