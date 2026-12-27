//! Permissions domain: approval receipts, tool policy, project trust, fences, egress and
//! computer-use policy. Design §4.3, R4.
//!
//! A persistent approval is written to the policy document first; only after that commit
//! succeeds is a single `once` reply sent to the engine, under the same request lock
//! ([`PermissionsService`] is a single writer: every decision runs to its end before the next).
//!
//! Modules: [`fingerprint`] (canonical fingerprint and risk), [`rules`] (capability rules and the
//! policy evaluator), [`partitions`] (for whom and where a saved rule counts), [`protected`] (the one
//! list of protected locations), [`directory_fence`] (directory-write approval), [`free_writes`] and
//! [`write_locations`] (what is written without a question), [`installs`] (what the word of the user for an
//! installation opens, and which one runs outside of the fence), [`egress_cua`] (egress
//! passes and computer-use grants),
//! [`egress_documents`] (the remembered sites and the pass log), [`egress_held`] (the state machine of
//! connections held at the egress proxies), [`egress_notice`] (what the engine is told of a
//! connection that waits or was refused), `public_suffix` (which hosts are one site), [`tool_policy`] (the document of
//! the user's tool settings), [`tool_inventory`] (every tool with the rule it goes by), [`unfence`] (when
//! one tool call may leave the fence), [`network_activity`] (when its connections need no question) and
//! [`approval_reply`] (the engine reply port and which answers a card may offer).
#![forbid(unsafe_code)]

pub mod approval_reply;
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
pub mod protected;
mod public_suffix;
pub mod rules;
pub mod tool_inventory;
pub mod tool_policy;
pub mod unfence;
pub mod write_locations;

pub use approval_reply::{
    ApprovalChoice, ApprovalReplyPort, PolicyBasis, RememberBasis, RememberPlan, can_remember, can_remember_request, remember_plan,
    remembers_all_project_edits,
};
pub use public_suffix::is_public_name;

use std::collections::{BTreeMap, BTreeSet};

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
    /// Rejections whose reply may or may not have reached the engine. Until the rejection is
    /// replayed and settles, no decision on the request is accepted.
    pub awaiting_rejections: BTreeMap<ApprovalRequestId, AwaitingRejection>,
    /// Pending requests asked as directory writes. Only
    /// [`PermissionsService::decide_directory_write`] decides them, because only it re-stats the
    /// target's real path and `(device, inode)` before anything is released.
    pub directory_writes: BTreeSet<ApprovalRequestId>,
    /// Directories that may still be open in the live fence after a failed persistent save or
    /// unconfirmed fence revision whose rollback has not yet been confirmed.
    pub open_unsettled_fences: BTreeMap<ApprovalRequestId, directory_fence::UnsettledFence>,
    /// Generic persistent policy additions written by a request before its decision settled; a
    /// narrower choice or rejection rolls back exactly these additions.
    pub unsettled_policies: BTreeMap<ApprovalRequestId, PolicyWriteDelta>,
    /// Directory-write rule additions written by a request before its decision settled; a narrower
    /// choice or rejection rolls back exactly these additions.
    pub unsettled_folder_rules: BTreeMap<ApprovalRequestId, (ApprovalScope, partitions::AddedCapabilityRules)>,
}

/// Persistent policy additions made by one decision attempt before settlement.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PolicyWriteDelta {
    pub scope: Option<ApprovalScope>,
    pub capability_rules: partitions::AddedCapabilityRules,
    pub egress_site: Option<egress_documents::EgressGrantRecord>,
    pub confirmed_site: Option<egress_documents::EgressSite>,
    pub recorded_key: Option<(ApprovalScope, PermissionFingerprint)>,
}

impl PolicyWriteDelta {
    #[must_use]
    pub fn with_scope(mut self, scope: ApprovalScope) -> Self {
        self.scope = Some(scope);
        self
    }

    pub fn for_key(scope: ApprovalScope, fingerprint: PermissionFingerprint) -> Self {
        Self { scope: Some(scope.clone()), recorded_key: Some((scope, fingerprint)), ..Self::default() }
    }

    pub fn has_additions(&self) -> bool {
        !self.capability_rules.is_empty() || self.egress_site.is_some() || self.recorded_key.is_some()
    }

    pub fn merge(&mut self, other: Self) {
        if other.scope.is_some() {
            self.scope = other.scope;
        }
        self.capability_rules.merge(other.capability_rules);
        if self.egress_site.is_none() {
            self.egress_site = other.egress_site;
        }
        if other.confirmed_site.is_some() {
            self.confirmed_site = other.confirmed_site;
        }
        if self.recorded_key.is_none() {
            self.recorded_key = other.recorded_key;
        }
    }

    /// Strips any addition that another settled decision independently confirmed.
    pub fn strip_confirmed(&mut self, settled: &Self) {
        self.capability_rules.strip_confirmed(&settled.capability_rules);
        if settled.confirmed_site.is_some()
            && self.egress_site.as_ref().map(|r| &r.site) == settled.confirmed_site.as_ref()
        {
            self.egress_site = None;
        }
        if settled.recorded_key.is_some() && self.recorded_key == settled.recorded_key {
            self.recorded_key = None;
        }
    }
}

/// Failure when persisting a generic policy, carrying any additions that may have landed on disk
/// during an unconfirmed write so a narrower choice or rejection rolls back only those additions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersistPolicyFailure {
    Definite(StorageFailure),
    Unconfirmed { failure: MutationFailure<StorageFailure>, delta: Box<PolicyWriteDelta> },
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

/// A decision whose reply outcome is unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AwaitingReconciliation {
    pub decision_id: DecisionId,
    pub scope: ApprovalScope,
    pub fingerprint: PermissionFingerprint,
    pub fence: EpochFence,
}

/// A rejection whose reply outcome is unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AwaitingRejection {
    /// The fingerprint the request was shown with.
    pub fingerprint: PermissionFingerprint,
    /// The fence the rejection was sent under; a replay sends it under the same one.
    pub fence: EpochFence,
}

/// A decision that was recorded before its reply and never settled, by this run or an earlier one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnresolvedDecision {
    pub decision_id: DecisionId,
    /// What it allows; `None` for a rejection.
    pub allows: Option<ApprovalScope>,
}

/// The durable state of one request's decision, recorded through [`Ports::record_decision_state`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecisionState {
    /// Written before the reply is sent: after a crash or an unconfirmed reply, only this exact
    /// decision may be replayed.
    AwaitingReconciliation(AwaitingReconciliation),
    /// A rejection was sent and its arrival is not confirmed: only the rejection may be replayed,
    /// and no approval is accepted meanwhile.
    RejectionAwaitingReconciliation(AwaitingRejection),
    /// The reply was confirmed.
    Settled(ApprovalReceipt),
    /// The engine refused the reply, a rejection was confirmed, or the request's identity ended;
    /// nothing is awaited.
    Cleared,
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
    fn persist_policy(
        &self,
        scope: &ApprovalScope,
        fingerprint: &PermissionFingerprint,
    ) -> Result<PolicyWriteDelta, PersistPolicyFailure>;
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
    /// Takes back only the policy additions recorded in `delta` from an earlier unsettled write
    /// before settling a narrower choice or rejection.
    fn rollback_persisted_policy(&self, delta: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>>;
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
    Fresh(AwaitingReconciliation),
    /// The same decision again after an unconfirmed reply: reply again, persist nothing.
    Reconciling(AwaitingReconciliation),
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
                    self.snapshot.directory_writes.clear();
                    self.snapshot.open_unsettled_fences.clear();
                    self.snapshot.unsettled_policies.clear();
                    self.snapshot.unsettled_folder_rules.clear();
                    let awaiting = std::mem::take(&mut self.snapshot.awaiting).into_keys();
                    let rejections = std::mem::take(&mut self.snapshot.awaiting_rejections).into_keys();
                    for request in awaiting.chain(rejections) {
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

    /// Nobody waits for `request` any more: it was answered, here or elsewhere, or its deadline passed. It can no
    /// longer be decided, and nothing is replied.
    pub fn withdraw(&mut self, request: &ApprovalRequestId) {
        self.snapshot.pending.remove(request);
        self.snapshot.directory_writes.remove(request);
        self.snapshot.open_unsettled_fences.remove(request);
        self.snapshot.unsettled_policies.remove(request);
        self.snapshot.unsettled_folder_rules.remove(request);
    }

    /// The reply to `request` found nobody who waits for it: an engine that stops a call says nothing of the question
    /// the call had asked. So the request is over, unless something it saved or opened could not be taken back: a
    /// refusal still does that.
    pub(crate) fn found_nobody(&mut self, request: &ApprovalRequestId) -> DomainError {
        if self.left_something(request) {
            return DomainError::ReplyRefused;
        }
        self.withdraw(request);
        DomainError::UnknownRequest
    }

    /// Whether an answer to `request` that did not settle left a folder open or a rule saved.
    fn left_something(&self, request: &ApprovalRequestId) -> bool {
        self.snapshot.open_unsettled_fences.contains_key(request)
            || self.snapshot.unsettled_policies.contains_key(request)
            || self.snapshot.unsettled_folder_rules.contains_key(request)
    }

    /// The decision that an answer to `request` repeats, `earlier` being the one that never settled: `None` when it is
    /// a decision of its own. What may have reached the engine is only ever sent again, under the id it had; any other
    /// answer waits until it settled. What failed here before the engine was told holds no other answer up.
    pub fn repeats(
        &self,
        request: &ApprovalRequestId,
        allows: Option<&ApprovalScope>,
        earlier: Option<&UnresolvedDecision>,
    ) -> Result<Option<DecisionId>, DomainError> {
        let awaiting = self.snapshot.awaiting.get(request);
        if let Some(awaiting) = awaiting.filter(|_| allows.is_some()) {
            // Whether it is the same answer is seen as it is decided.
            return Ok(Some(awaiting.decision_id.clone()));
        }
        let Some(earlier) = earlier else { return Ok(None) };
        let was_sent = awaiting.is_some() || self.snapshot.awaiting_rejections.contains_key(request);
        let failed_here = !was_sent && self.left_something(request);
        match (allows, &earlier.allows) {
            (Some(scope), Some(allowed)) if scope == allowed => Ok(Some(earlier.decision_id.clone())),
            _ if failed_here => Ok(None),
            (None, None) => Ok(Some(earlier.decision_id.clone())),
            _ => Err(DomainError::DecisionPendingReconciliation),
        }
    }

    /// True when `decision` already belongs to a different request: a decision id is minted for
    /// one request and cannot approve another.
    fn decision_used_elsewhere(&self, request: &ApprovalRequestId, decision: &DecisionId) -> bool {
        self.snapshot.receipts.iter().any(|receipt| &receipt.decision_id == decision && &receipt.request_id != request)
            || self
                .snapshot
                .awaiting
                .iter()
                .any(|(other, awaiting)| &awaiting.decision_id == decision && other != request)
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
        if self.snapshot.awaiting_rejections.contains_key(request) {
            // The rejection may already have reached the engine.
            return Err(DomainError::DecisionPendingReconciliation);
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
        Ok(if replaying { Admission::Reconciling(candidate) } else { Admission::Fresh(candidate) })
    }

    /// Records the decision (unless replaying), sends exactly one `once` reply and settles.
    pub(crate) fn reply_and_settle(
        &mut self,
        request: &ApprovalRequestId,
        candidate: AwaitingReconciliation,
        replaying: bool,
        ports: &dyn Ports,
        clock: &dyn ClockPort,
    ) -> Result<ApprovalReceipt, DomainError> {
        // Write-ahead: the decision is durable before the reply can reach the engine.
        if !replaying
            && ports.record_decision_state(request, &DecisionState::AwaitingReconciliation(candidate.clone())).is_err()
        {
            return Err(DomainError::SaveFailed);
        }
        match ports.reply_once(request, &candidate.fence) {
            Ok(()) => {}
            Err(MutationFailure::Ambiguous { .. }) => {
                self.snapshot.awaiting.insert(request.clone(), candidate);
                return Err(DomainError::ReplyUnconfirmed);
            }
            Err(MutationFailure::Definite { error }) => {
                self.snapshot.awaiting.remove(request);
                // The durable record may stay at "awaiting"; that only refuses other decisions.
                ports.record_decision_state(request, &DecisionState::Cleared).ok();
                return Err(not_taken(error));
            }
        }
        let receipt = ApprovalReceipt {
            decision_id: candidate.decision_id,
            request_id: request.clone(),
            fingerprint: candidate.fingerprint,
            scope: candidate.scope,
            decided_at: clock.now_utc(),
            fence: candidate.fence,
        };
        self.snapshot.awaiting.remove(request);
        self.snapshot.pending.remove(request);
        self.snapshot.directory_writes.remove(request);
        self.snapshot.open_unsettled_fences.remove(request);
        if let Some(settled) = self.snapshot.unsettled_policies.remove(request) {
            for other in self.snapshot.unsettled_policies.values_mut() {
                other.strip_confirmed(&settled);
            }
        }
        if let Some((_, settled_folders)) = self.snapshot.unsettled_folder_rules.remove(request) {
            for (_, other) in self.snapshot.unsettled_folder_rules.values_mut() {
                other.strip_confirmed(&settled_folders);
            }
        }
        self.snapshot.receipts.push(receipt.clone());
        // The reply is confirmed. If this record fails, the durable state stays at "awaiting" and
        // a restart settles it by replaying this same decision.
        ports.record_decision_state(request, &DecisionState::Settled(receipt.clone())).ok();
        Ok(receipt)
    }

    pub(crate) fn record_unsettled_policy(&mut self, request: &ApprovalRequestId, delta: PolicyWriteDelta) {
        self.snapshot
            .unsettled_policies
            .entry(request.clone())
            .and_modify(|existing| existing.merge(delta.clone()))
            .or_insert(delta);
    }

    pub(crate) fn record_unsettled_folder_rules(
        &mut self,
        request: &ApprovalRequestId,
        scope: ApprovalScope,
        added: partitions::AddedCapabilityRules,
    ) {
        self.snapshot
            .unsettled_folder_rules
            .entry(request.clone())
            .and_modify(|(prev_scope, existing)| {
                *prev_scope = scope.clone();
                existing.merge(added.clone());
            })
            .or_insert((scope, added));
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
        let admission = self.admit(request, decision, fingerprint, scope, fence)?;
        if !matches!(admission, Admission::Settled(_)) && self.snapshot.directory_writes.contains(request) {
            // The shown fingerprint alone would skip the real-path and `(device, inode)` re-stat.
            return Err(DomainError::DirectoryWriteNeedsIdentityCheck);
        }
        match admission {
            Admission::Settled(receipt) => Ok(receipt),
            Admission::Reconciling(candidate) => {
                let settled = self.reply_and_settle(request, candidate, true, ports, clock);
                if matches!(settled, Err(DomainError::UnknownRequest)) {
                    // Most likely the first reply arrived: what the user allowed with it stays.
                    self.withdraw(request);
                }
                settled
            }
            Admission::Fresh(candidate) => {
                if let Some(previous) = self.snapshot.unsettled_policies.get(request).cloned()
                    && (!is_persistent(scope) || previous.scope.as_ref() != Some(scope))
                {
                    if previous.has_additions() {
                        ports.rollback_persisted_policy(&previous).map_err(|_| DomainError::SaveFailed)?;
                    }
                    self.snapshot.unsettled_policies.remove(request);
                }
                if is_persistent(scope) {
                    match ports.persist_policy(scope, fingerprint) {
                        Ok(delta) => {
                            self.record_unsettled_policy(request, delta.with_scope(scope.clone()));
                        }
                        Err(PersistPolicyFailure::Unconfirmed { delta, .. }) => {
                            self.record_unsettled_policy(request, (*delta).with_scope(scope.clone()));
                            return Err(DomainError::SaveFailed);
                        }
                        Err(PersistPolicyFailure::Definite(_)) => {
                            return Err(DomainError::SaveFailed);
                        }
                    }
                }
                let settled = self.reply_and_settle(request, candidate, false, ports, clock);
                if matches!(settled, Err(DomainError::ReplyRefused | DomainError::UnknownRequest))
                    && let Some(unsettled) = self.snapshot.unsettled_policies.get(request).cloned()
                    && (!unsettled.has_additions() || ports.rollback_persisted_policy(&unsettled).is_ok())
                {
                    self.snapshot.unsettled_policies.remove(request);
                }
                match settled {
                    Err(DomainError::UnknownRequest) => Err(self.found_nobody(request)),
                    settled => settled,
                }
            }
        }
    }

    /// Rejects one request with exactly one `reject` reply. When its arrival is not confirmed,
    /// the rejection is recorded as awaiting reconciliation and only the same rejection is
    /// accepted again; its replay settles the request.
    pub(crate) fn reject(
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
        let (candidate, replaying) = match self.snapshot.awaiting_rejections.get(request) {
            Some(awaiting) => (awaiting.clone(), true),
            None => match self.snapshot.pending.get(request) {
                Some(fingerprint) => (AwaitingRejection { fingerprint: *fingerprint, fence: fence.clone() }, false),
                None => return Err(DomainError::UnknownRequest),
            },
        };
        if !replaying && let Some(unsettled) = self.snapshot.unsettled_policies.get(request).cloned() {
            if unsettled.has_additions() {
                ports.rollback_persisted_policy(&unsettled).map_err(|_| DomainError::SaveFailed)?;
            }
            self.snapshot.unsettled_policies.remove(request);
        }
        // Write-ahead: the rejection is durable before the reply can reach the engine.
        if !replaying
            && ports
                .record_decision_state(request, &DecisionState::RejectionAwaitingReconciliation(candidate.clone()))
                .is_err()
        {
            return Err(DomainError::SaveFailed);
        }
        match ports.reply_reject(request, &candidate.fence) {
            Ok(()) => {}
            Err(MutationFailure::Ambiguous { .. }) => {
                self.snapshot.awaiting_rejections.insert(request.clone(), candidate);
                return Err(DomainError::ReplyUnconfirmed);
            }
            Err(MutationFailure::Definite { error }) => {
                self.snapshot.awaiting_rejections.remove(request);
                ports.record_decision_state(request, &DecisionState::Cleared).ok();
                return Err(match not_taken(error) {
                    DomainError::UnknownRequest => self.found_nobody(request),
                    refused => refused,
                });
            }
        }
        self.snapshot.awaiting_rejections.remove(request);
        self.withdraw(request);
        ports.record_decision_state(request, &DecisionState::Cleared).ok();
        Ok(())
    }
}

/// Why the engine did not take a reply, as far as anybody goes by it: whether it knows the request at all.
fn not_taken(error: DomainError) -> DomainError {
    if error == DomainError::UnknownRequest { error } else { DomainError::ReplyRefused }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
