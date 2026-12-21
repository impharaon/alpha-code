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
    /// Decisions whose `once` reply may or may not have reached the engine. Until the same
    /// decision is replayed and settles, no other decision on the request is accepted.
    pub awaiting: BTreeMap<ApprovalRequestId, AwaitingReconciliation>,
}

/// A decision whose reply outcome is unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AwaitingReconciliation {
    pub decision_id: DecisionId,
    pub scope: ApprovalScope,
    pub fingerprint: PermissionFingerprint,
    pub fence: EpochFence,
}

/// The durable state of one request's decision, recorded through [`Ports::record_decision_state`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecisionState {
    /// Written before the reply is sent: after a crash or an unconfirmed reply, only this exact
    /// decision may be replayed.
    AwaitingReconciliation(AwaitingReconciliation),
    /// The reply was confirmed.
    Settled(ApprovalReceipt),
    /// The engine refused the reply, or the request's identity ended; nothing is awaited.
    Cleared,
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
    #[error("an earlier decision on this request awaits reconciliation")]
    DecisionPendingReconciliation,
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
    /// Durably records a request's decision state (write-ahead before the reply).
    fn record_decision_state(
        &self,
        request: &ApprovalRequestId,
        state: &DecisionState,
    ) -> Result<(), MutationFailure<StorageFailure>>;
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
                    // Requests shown under the previous identity can no longer be decided, and
                    // the engine generation that might have received an unconfirmed reply is gone.
                    self.snapshot.pending.clear();
                    for request in std::mem::take(&mut self.snapshot.awaiting).into_keys() {
                        // A record left at "awaiting" only keeps refusing a decision that can no
                        // longer be made; it never releases anything.
                        ports.record_decision_state(&request, &DecisionState::Cleared).ok();
                    }
                    self.fence = fence;
                }
                Ok(None)
            }
        }
    }

    /// Decides one request: idempotent replay first; a request awaiting reconciliation accepts
    /// only the same decision again; then fence and fingerprint checks; then "persist policy,
    /// record the decision, then exactly one `once` reply".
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
        let candidate = AwaitingReconciliation {
            decision_id: decision.clone(),
            scope: scope.clone(),
            fingerprint: *fingerprint,
            fence: fence.clone(),
        };
        let replaying = match self.snapshot.awaiting.get(request) {
            Some(awaiting) if *awaiting == candidate => true,
            Some(_) => return Err(DomainError::DecisionPendingReconciliation),
            None => false,
        };
        if !fence.admits(&self.fence) {
            return Err(DomainError::StaleFence);
        }
        match self.snapshot.pending.get(request) {
            None => return Err(DomainError::UnknownRequest),
            Some(shown) if shown != fingerprint => return Err(DomainError::FingerprintMismatch),
            Some(_) => {}
        }
        if !replaying {
            if is_persistent(scope) && ports.persist_policy(scope, fingerprint).is_err() {
                // Whether the failure is definite or ambiguous, the engine is not released: a
                // retry re-persists the same policy before the single reply.
                return Err(DomainError::SaveFailed);
            }
            // Write-ahead: the decision is durable before the reply can reach the engine.
            if ports.record_decision_state(request, &DecisionState::AwaitingReconciliation(candidate.clone())).is_err()
            {
                return Err(DomainError::SaveFailed);
            }
        }
        match ports.reply_once(request, fence) {
            Ok(()) => {}
            Err(MutationFailure::Ambiguous { .. }) => {
                self.snapshot.awaiting.insert(request.clone(), candidate);
                return Err(DomainError::ReplyUnconfirmed);
            }
            Err(MutationFailure::Definite { .. }) => {
                self.snapshot.awaiting.remove(request);
                // The durable record may stay at "awaiting"; that only refuses other decisions.
                ports.record_decision_state(request, &DecisionState::Cleared).ok();
                return Err(DomainError::ReplyRefused);
            }
        }
        let receipt = ApprovalReceipt {
            decision_id: decision.clone(),
            request_id: request.clone(),
            fingerprint: *fingerprint,
            scope: scope.clone(),
            decided_at: clock.now_utc(),
            fence: fence.clone(),
        };
        self.snapshot.awaiting.remove(request);
        self.snapshot.pending.remove(request);
        self.snapshot.receipts.push(receipt.clone());
        // The reply is confirmed. If this record fails, the durable state stays at "awaiting" and
        // a restart settles it by replaying this same decision.
        ports.record_decision_state(request, &DecisionState::Settled(receipt.clone())).ok();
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
        if self.snapshot.awaiting.contains_key(request) {
            return Err(DomainError::DecisionPendingReconciliation);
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
