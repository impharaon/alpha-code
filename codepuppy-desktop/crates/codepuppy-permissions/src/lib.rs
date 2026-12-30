//! Permissions domain: approval receipts, tool policy, project trust, fences, egress and
//! computer-use policy. Design §4.3, R4.
//!
//! Every decision goes one way: it is on record first, with all it is to write, then what it allows for good is written
//! to its document, then a single `once` reply is sent to the engine, under the same request lock
//! ([`PermissionsService`] is a single writer: every decision runs to its end before the next). It is on record until the
//! engine took it or everything it wrote is taken back, whoever is there to see to that.
//!
//! Modules: [`press`] (that record, and what else the presses on a card changed),
//! [`fingerprint`] (canonical fingerprint and risk), [`rules`] (capability rules and the
//! policy evaluator), [`partitions`] (for whom and where a saved rule counts), [`protected`] (the one
//! list of protected locations), [`directory_fence`] (directory-write approval), [`free_writes`] and
//! [`write_locations`] (what is written without a question), [`installs`] (what the word of the user for an
//! installation opens, and which one runs outside of the fence), [`egress_cua`] (egress
//! passes and computer-use grants),
//! [`egress_documents`] (the remembered sites and the pass log), [`egress_held`] (the state machine of
//! connections held at the egress proxies), [`egress_notice`] (what the engine is told of a
//! connection that waits or was refused), [`connector_view`] (what the page of a connector may ask of the application),
//! `public_suffix` (which hosts are one site), [`tool_policy`] (the document of
//! the user's tool settings), [`tool_inventory`] (every tool with the rule it goes by), [`unfence`] (when
//! one tool call may leave the fence), [`network_activity`] (when its connections need no question),
//! [`asked`] (what a request is about and who asks) and [`approval_reply`] (the engine reply port and which answers a
//! card may offer).
#![forbid(unsafe_code)]

pub mod approval_reply;
pub mod asked;
pub mod connector_view;
pub mod directory_fence;
pub mod egress_cua;
pub mod egress_documents;
pub mod egress_held;
pub mod egress_notice;
pub mod fingerprint;
pub mod free_writes;
pub mod installs;
pub mod network_activity;
pub mod partitions;
pub mod press;
pub mod protected;
mod public_suffix;
pub mod rules;
pub mod tool_inventory;
pub mod tool_policy;
pub mod unfence;
pub mod write_locations;

pub use approval_reply::{
    ApprovalChoice, ApprovalReplyPort, FolderAccess, PolicyBasis, RememberBasis, RememberPlan, can_remember,
    can_remember_request, offers_always, remember_plan, remembers_all_project_edits,
};
pub use press::{Decision, DecisionsOnDisk, PolicyWriteDelta, UnconfirmedDecision, UnconfirmedDecisions};
pub use public_suffix::is_public_name;

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{
    ApprovalReceipt, ApprovalRequestId, ApprovalScope, DecisionId, PermissionFingerprint,
};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{EpochFence, MutationFailure};
use codepuppy_contracts::storage::StorageFailure;

use crate::directory_fence::DirectoryApprovalPorts;

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub receipts: Vec<ApprovalReceipt>,
    /// Requests shown to the user and not yet decided, with the fingerprint they were shown with.
    pub pending: BTreeMap<ApprovalRequestId, PermissionFingerprint>,
    /// Pending requests asked as directory writes. Only
    /// [`PermissionsService::decide_directory_write`] decides them, because only it re-stats the
    /// target's real path and `(device, inode)` before anything is released.
    pub directory_writes: BTreeSet<ApprovalRequestId>,
    /// The decisions nobody confirmed yet, each with what the presses on its card changed.
    pub changes: BTreeMap<ApprovalRequestId, press::PressChange>,
    /// The disk may say something else of them.
    pub is_disk_behind: bool,
    /// It may say more of them, which could not be read so far.
    pub is_disk_closed: bool,
}

impl Snapshot {
    /// Whether a card waits for the answer again that the engine may have had.
    pub fn waits_for_the_same_answer(&self) -> bool {
        self.changes.iter().any(|(request, change)| change.is_awaited && self.pending.contains_key(request))
    }

    /// Whether something is to be taken back that was changed for a request nobody waits for any more, the disk is to hear
    /// what became of one, or nobody could read yet what an earlier run left.
    pub fn has_leftovers(&self) -> bool {
        self.is_disk_behind || self.is_disk_closed || self.changes.values().any(press::PressChange::is_over)
    }

    /// The decision about `request` that nobody confirmed yet, with what it wrote.
    pub fn unconfirmed(&self, request: &ApprovalRequestId) -> Option<&UnconfirmedDecision> {
        self.changes.get(request).map(|change| &change.record)
    }
}

/// What an asked request lets the engine do once approved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RequestKind {
    /// Decided through [`PermissionsService::decide`].
    #[default]
    Generic,
    /// A write into a directory the fence does not yet allow; decided only through
    /// [`PermissionsService::decide_directory_write`].
    DirectoryWrite,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// The engine asked for approval; the user is shown facts with this fingerprint.
    Asked {
        request: ApprovalRequestId,
        fingerprint: PermissionFingerprint,
        fence: EpochFence,
        /// Fixed when the card is shown; it decides which decision path may settle the request.
        kind: RequestKind,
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
        /// As that of [`Self::Decide`].
        decision: DecisionId,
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
    #[error("this decision was already used for another request")]
    DecisionReused,
    #[error("the request does not target a directory")]
    NotADirectoryTarget,
    #[error("a directory write is decided only after its target is checked again")]
    DirectoryWriteNeedsIdentityCheck,
    #[error("the target is a protected location")]
    ProtectedTarget,
    #[error("the target directory can no longer be identified")]
    TargetUnavailable,
    #[error("the fence refused the directory")]
    FenceGrantFailed,
    #[error("the engine runs without a fence, so no directory can be granted")]
    NoFence,
    #[error("the fence grant was sent but its effect is not confirmed")]
    FenceGrantUnconfirmed,
}

/// Policy persistence and the engine replies.
pub trait Ports: Send + Sync {
    /// What an answer that allows `scope` has to add to the policy, and what of it is there. Nothing is written.
    fn plan_policy(
        &self,
        scope: &ApprovalScope,
        fingerprint: &PermissionFingerprint,
    ) -> Result<PolicyWriteDelta, StorageFailure>;
    /// Adds what `delta` says was not there.
    fn persist_policy(&self, delta: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>>;
    /// Takes back exactly what `delta` says was added, as far as that stands.
    fn rollback_persisted_policy(&self, delta: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>>;
    /// The single `once` reply. A persistent scope never reaches the engine as `always`.
    fn reply_once(&self, request: &ApprovalRequestId, fence: &EpochFence) -> Result<(), MutationFailure<DomainError>>;
    fn reply_reject(&self, request: &ApprovalRequestId, fence: &EpochFence)
    -> Result<(), MutationFailure<DomainError>>;
    /// Reads what the disk has of the decisions nobody confirmed, but for what was read before.
    fn look(&self) -> DecisionsOnDisk;
    /// Puts `decisions` on the disk, all in one write and in the place of those that were read there. After a crash that is all
    /// that is known of them.
    fn record_decision_state(&self, decisions: &UnconfirmedDecisions) -> Result<(), MutationFailure<StorageFailure>>;
}

/// Scopes that outlive the engine process and therefore go to the policy document first.
/// `Session` is held by the engine for the running session only and is not persisted here.
pub const fn is_persistent(scope: &ApprovalScope) -> bool {
    matches!(scope, ApprovalScope::Project { .. } | ApprovalScope::User)
}

/// How a decision enters the write path after the side-effect-free checks.
pub(crate) enum Admission {
    /// The same decision already settled: its receipt, no port call.
    Settled(ApprovalReceipt),
    /// A new decision on a pending request.
    Fresh(Decision),
    /// The same decision again after an unconfirmed reply: reply again, persist nothing.
    Reconciling(Decision),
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
            Command::Asked { request, fingerprint, fence, kind } => {
                if !fence.admits(&self.fence) {
                    return Err(DomainError::StaleFence);
                }
                match kind {
                    RequestKind::Generic => self.snapshot.directory_writes.remove(&request),
                    RequestKind::DirectoryWrite => self.snapshot.directory_writes.insert(request.clone()),
                };
                self.is_asked(&request);
                self.snapshot.pending.insert(request, fingerprint);
                Ok(None)
            }
            Command::Decide { request, decision, fingerprint, scope, fence } => {
                self.decide(&request, &decision, &fingerprint, &scope, &fence, ports, clock).map(Some)
            }
            Command::Reject { request, decision, fence } => {
                self.reject(&request, &decision, &fence, ports, None)?;
                Ok(None)
            }
            Command::FenceAdvanced(fence) => {
                if fence != self.fence {
                    // Requests shown under the previous identity can no longer be decided, and
                    // the engine generation that might have received an unconfirmed reply is gone.
                    self.nobody_answers_any_more();
                    self.fence = fence;
                    self.record(ports).ok();
                }
                Ok(None)
            }
        }
    }

    /// The decision that an answer to `request` repeats that `allows` this: `None` when it is a decision of its own. What
    /// may have reached the engine is only ever sent again, under the id it had, also after a restart; any other answer
    /// waits until it settled. What failed here before the engine was told holds no other answer up.
    pub fn repeats(
        &self,
        request: &ApprovalRequestId,
        allows: Option<&ApprovalScope>,
    ) -> Result<Option<DecisionId>, DomainError> {
        let Some(change) = self.snapshot.changes.get(request) else { return Ok(None) };
        let earlier = &change.record.decision;
        match (allows, &earlier.allows) {
            // Whether it is the same answer is seen as it is decided.
            (Some(_), Some(_)) if change.is_awaited => Ok(Some(earlier.id.clone())),
            (Some(scope), Some(allowed)) if scope == allowed => Ok(Some(earlier.id.clone())),
            _ if !change.is_awaited => Ok(None),
            (None, None) => Ok(Some(earlier.id.clone())),
            _ => Err(DomainError::DecisionPendingReconciliation),
        }
    }

    /// True when `decision` already belongs to a different request: a decision id is minted for
    /// one request and cannot approve another.
    fn decision_used_elsewhere(&self, request: &ApprovalRequestId, decision: &DecisionId) -> bool {
        let is_known = |(other, id): (&ApprovalRequestId, &DecisionId)| id == decision && other != request;
        let receipts = self.snapshot.receipts.iter().map(|receipt| (&receipt.request_id, &receipt.decision_id));
        let changes = self.snapshot.changes.iter().map(|(request, change)| (request, &change.record.decision.id));
        receipts.chain(changes).any(is_known)
    }

    /// The side-effect-free part of every decision: idempotent replay first; a decision id used
    /// for another request is refused; a request awaiting reconciliation accepts only the same
    /// decision again; then fence and fingerprint checks.
    pub(crate) fn admit(
        &self,
        request: &ApprovalRequestId,
        decision: &DecisionId,
        fingerprint: &PermissionFingerprint,
        scope: &ApprovalScope,
        fence: &EpochFence,
    ) -> Result<Admission, DomainError> {
        if let Some(receipt) = self.receipt_of(request, decision) {
            return Ok(Admission::Settled(receipt.clone()));
        }
        if self.decision_used_elsewhere(request, decision) {
            return Err(DomainError::DecisionReused);
        }
        let candidate = Decision {
            id: decision.clone(),
            allows: Some(scope.clone()),
            fingerprint: *fingerprint,
            fence: fence.clone(),
        };
        let awaited = self.snapshot.changes.get(request).filter(|change| change.is_awaited);
        if awaited.is_some_and(|awaited| awaited.record.decision != candidate) {
            // That one, which may be a rejection, may already have reached the engine.
            return Err(DomainError::DecisionPendingReconciliation);
        }
        if !fence.admits(&self.fence) {
            return Err(DomainError::StaleFence);
        }
        match self.snapshot.pending.get(request) {
            None => return Err(DomainError::UnknownRequest),
            Some(shown) if shown != fingerprint => return Err(DomainError::FingerprintMismatch),
            Some(_) => {}
        }
        Ok(if awaited.is_some() { Admission::Reconciling(candidate) } else { Admission::Fresh(candidate) })
    }

    /// Sends exactly one `once` reply for the `decision` on record, which allows `scope`, and settles.
    pub(crate) fn reply_and_settle(
        &mut self,
        request: &ApprovalRequestId,
        scope: &ApprovalScope,
        decision: Decision,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
        clock: &dyn ClockPort,
    ) -> Result<ApprovalReceipt, DomainError> {
        match ports.reply_once(request, &decision.fence) {
            Ok(()) => {}
            Err(MutationFailure::Ambiguous { .. }) => {
                self.sent(request);
                return Err(DomainError::ReplyUnconfirmed);
            }
            Err(MutationFailure::Definite { error }) => return Err(self.not_taken(request, &error, ports, folders)),
        }
        let receipt = ApprovalReceipt {
            decision_id: decision.id,
            request_id: request.clone(),
            fingerprint: decision.fingerprint,
            scope: scope.clone(),
            decided_at: clock.now_utc(),
            fence: decision.fence,
        };
        self.settle(request);
        self.snapshot.receipts.push(receipt.clone());
        // The reply is confirmed. What the disk does not take now it is told again.
        self.record(ports).ok();
        Ok(receipt)
    }

    /// Decides one request: idempotent replay first; a request awaiting reconciliation accepts
    /// only the same decision again; then fence and fingerprint checks; then "record the decision,
    /// persist the policy, then exactly one `once` reply".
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
        let admission = self.admit(request, decision, fingerprint, scope, fence)?;
        if !matches!(admission, Admission::Settled(_)) && self.snapshot.directory_writes.contains(request) {
            // The shown fingerprint alone would skip the real-path and `(device, inode)` re-stat.
            return Err(DomainError::DirectoryWriteNeedsIdentityCheck);
        }
        let decision = match admission {
            Admission::Settled(receipt) => return Ok(receipt),
            Admission::Reconciling(decision) => decision,
            Admission::Fresh(_) if self.is_over(request) => return Err(self.end(request, ports, None)),
            Admission::Fresh(decision) => {
                let added = self.begin(request, &decision, ports, None)?;
                if is_persistent(scope)
                    && let Err(error) = self.write_down(request, &added, ports)
                {
                    self.give_up(request, ports, None);
                    return Err(error);
                }
                decision
            }
        };
        self.reply_and_settle(request, scope, decision, ports, None, clock)
    }

    /// Rejects one request with exactly one `reject` reply, after everything was taken back that an earlier answer to
    /// it changed. When its arrival is not confirmed, the rejection is recorded as awaiting reconciliation and only the
    /// same rejection is accepted again; its replay settles the request.
    pub(crate) fn reject(
        &mut self,
        request: &ApprovalRequestId,
        decision: &DecisionId,
        fence: &EpochFence,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
    ) -> Result<(), DomainError> {
        if !fence.admits(&self.fence) {
            return Err(DomainError::StaleFence);
        }
        let awaited = self.snapshot.changes.get(request).filter(|change| change.is_awaited);
        let fence = match awaited.map(|awaited| &awaited.record.decision) {
            Some(awaited) if awaited.allows.is_some() => return Err(DomainError::DecisionPendingReconciliation),
            Some(awaited) => awaited.fence.clone(),
            None => {
                let fingerprint = *self.snapshot.pending.get(request).ok_or(DomainError::UnknownRequest)?;
                if self.is_over(request) {
                    return Err(self.end(request, ports, folders));
                }
                self.take_back(request, false, ports, folders)?;
                let decision = Decision { id: decision.clone(), allows: None, fingerprint, fence: fence.clone() };
                let record = UnconfirmedDecision::new(decision, PolicyWriteDelta::default());
                self.put_on_record(request, record, ports)?;
                fence.clone()
            }
        };
        match ports.reply_reject(request, &fence) {
            Ok(()) => {}
            Err(MutationFailure::Ambiguous { .. }) => {
                self.sent(request);
                return Err(DomainError::ReplyUnconfirmed);
            }
            Err(MutationFailure::Definite { error }) => return Err(self.not_taken(request, &error, ports, folders)),
        }
        self.withdraw(request, None);
        self.record(ports).ok();
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
