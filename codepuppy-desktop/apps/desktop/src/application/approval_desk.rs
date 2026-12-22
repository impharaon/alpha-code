//! The approval desk: what stands between the engine's approval requests and the permissions
//! domain.
//!
//! The desk owns the facts of every request the user is shown. A persistent decision is written to
//! the capability rules document first; only then does the permissions domain send the single
//! `once` reply (design §4.3). A directory write is decided only through the identity re-check.
//!
//! The engine-control need belongs to the session domain and the approval-reply need to the
//! permissions domain; both are re-exported here for their callers.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::entities::{
    AccountId, ApprovalReceipt, ApprovalRequestId, ApprovalScope, CanonicalDirectory, DecisionId,
    PermissionFingerprint, ProjectId, SessionId, WorkspaceId,
};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{EpochFence, MutationFailure};
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_permissions::directory_fence::{DirectoryApprovalPorts, DirectoryWriteDecision, ProtectedRoots};
use codepuppy_permissions::fingerprint::{ApprovalFacts, canonical_permission_fingerprint};
use codepuppy_permissions::rules::{SavedAt, persistable_rules_for_call};
use codepuppy_permissions::{
    Command as PermissionsCommand, DecisionState, DomainError as PermissionsError, PermissionsService, RequestKind,
};
use codepuppy_storage::{
    ApprovalDecisionJournalStore, PersistedDecisionKind, PersistedDecisionRecord, PersistedDecisionState,
    PolicyJsonStores,
};

pub use codepuppy_permissions::{ApprovalReplyPort, can_remember};
pub use codepuppy_session::{ControlFailure, EngineControl, EngineControlPort, controls_of};

use crate::composition::local::{partition_of, persist_rules};

/// Where an approval request came from: the open workspace whose call asked. "Always" is remembered
/// for this project, whichever window's chat answers the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalOrigin {
    pub project: ProjectId,
    pub workspace: WorkspaceId,
    pub directory: CanonicalDirectory,
}

/// One approval request the engine asked for, with the facts the card shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingApproval {
    pub request: ApprovalRequestId,
    pub session: SessionId,
    pub facts: ApprovalFacts,
    pub title: String,
    pub fingerprint: PermissionFingerprint,
    /// The identity the request was asked under.
    pub fence: EpochFence,
    /// The workspace the request came from; `None` when nothing names a single one.
    pub origin: Option<ApprovalOrigin>,
}

impl PendingApproval {
    /// What a card drawn for this request decides.
    pub fn presented(&self) -> PresentedApproval {
        PresentedApproval {
            request: self.request.clone(),
            fingerprint: self.fingerprint,
            fence: self.fence.clone(),
            directory_write: self.facts.target_identity.is_some(),
            origin: self.origin.clone(),
        }
    }
}

/// The approval card a window drew. Its buttons decide exactly this request, with the facts and the
/// identity it was drawn with: a press on a card another window already answered never reaches the
/// request that replaced it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentedApproval {
    pub request: ApprovalRequestId,
    pub fingerprint: PermissionFingerprint,
    pub fence: EpochFence,
    pub directory_write: bool,
    pub origin: Option<ApprovalOrigin>,
}

/// How the user answered a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalChoice {
    Once,
    /// Remembered for the project the request came from.
    Always {
        project: ProjectId,
        workspace_key: String,
    },
    Deny,
}

/// The policy partition a remembered decision is saved in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecisionContext {
    pub account: Option<AccountId>,
}

/// Where one decision writes: the policy documents, the engine's replies, the directory-write
/// re-check with its fence, and the locations no directory approval may reach.
pub struct DecisionStores<'a> {
    pub policy: &'a PolicyJsonStores,
    pub replies: Option<&'a Arc<dyn ApprovalReplyPort>>,
    pub directory: &'a dyn DirectoryApprovalPorts,
    pub protected: &'a ProtectedRoots,
}

/// The decision states of this data root: in memory, and on disk in the approval journal while a
/// reply is unconfirmed, so an unconfirmed decision keeps its original id across a restart.
struct JournalState {
    /// `None` when there is no journal, or the one on disk cannot be read: it is then never
    /// overwritten and decisions are kept in memory only.
    store: Option<ApprovalDecisionJournalStore>,
    unreadable: bool,
    states: BTreeMap<ApprovalRequestId, DecisionState>,
    /// Unresolved decisions an earlier run journaled; only the same decision may settle them.
    restored: BTreeMap<ApprovalRequestId, PersistedDecisionRecord>,
}

impl JournalState {
    fn open(store: Option<ApprovalDecisionJournalStore>) -> Self {
        let Some(store) = store else {
            return Self { store: None, unreadable: false, states: BTreeMap::new(), restored: BTreeMap::new() };
        };
        match store.load() {
            Ok(decisions) => {
                let restored = decisions
                    .into_iter()
                    .filter(|(_, record)| record.state == PersistedDecisionState::AwaitingReconciliation)
                    .collect();
                Self { store: Some(store), unreadable: false, states: BTreeMap::new(), restored }
            }
            Err(_) => Self { store: None, unreadable: true, states: BTreeMap::new(), restored: BTreeMap::new() },
        }
    }

    fn record(
        &mut self,
        request: &ApprovalRequestId,
        state: &DecisionState,
        reject_decision: Option<&DecisionId>,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let persisted = match state {
            DecisionState::AwaitingReconciliation(candidate) => Some(PersistedDecisionRecord {
                decision_id: candidate.decision_id.clone(),
                kind: PersistedDecisionKind::Allow { scope: candidate.scope.clone() },
                fingerprint: candidate.fingerprint,
                fence: candidate.fence.clone(),
                state: PersistedDecisionState::AwaitingReconciliation,
            }),
            DecisionState::RejectionAwaitingReconciliation(rejection) => Some(PersistedDecisionRecord {
                decision_id: reject_decision.cloned().ok_or(MutationFailure::definite(StorageFailure::Other))?,
                kind: PersistedDecisionKind::Reject,
                fingerprint: rejection.fingerprint,
                fence: rejection.fence.clone(),
                state: PersistedDecisionState::AwaitingReconciliation,
            }),
            // A confirmed or ended decision awaits nothing: the journal only holds unresolved ones.
            DecisionState::Settled(_) | DecisionState::Cleared => None,
        };
        if let Some(store) = &self.store {
            match &persisted {
                Some(record) => store.record(request, record)?,
                None => store.clear(request)?,
            }
        }
        match persisted {
            Some(record) => {
                self.restored.insert(request.clone(), record);
            }
            None => {
                self.restored.remove(request);
            }
        }
        self.states.insert(request.clone(), state.clone());
        Ok(())
    }

    /// The unresolved decision an earlier run journaled for `request` under `fence`.
    fn unresolved(&self, request: &ApprovalRequestId, fence: &EpochFence) -> Option<&PersistedDecisionRecord> {
        self.restored.get(request).filter(|record| &record.fence == fence)
    }

    /// Forgets every unresolved decision made under another identity.
    fn fence_advanced(&mut self, fence: &EpochFence) {
        let stale: Vec<ApprovalRequestId> = self
            .restored
            .iter()
            .filter(|(_, record)| &record.fence != fence)
            .map(|(request, _)| request.clone())
            .collect();
        for request in stale {
            // Forgetting an unresolved decision of a gone identity is best effort: a record left on
            // disk is never replayed under another fence.
            self.record(&request, &DecisionState::Cleared, None).ok();
        }
    }
}

/// Approval requests waiting for the user and the permissions domain that decides them.
pub struct ApprovalDesk {
    service: PermissionsService,
    pending: Vec<PendingApproval>,
    journal: Arc<Mutex<JournalState>>,
}

/// Why a decision did not settle.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ApprovalError {
    #[error("no approval request has this id")]
    Unknown,
    #[error("a decision id could not be minted")]
    NoDecisionId,
    #[error(transparent)]
    Permissions(#[from] PermissionsError),
}

impl ApprovalDesk {
    /// A desk under `fence`. The journal's unresolved decisions are read once here; a journal that
    /// cannot be read is reported ([`Self::journal_unreadable`]) and never overwritten.
    pub fn new(fence: EpochFence, journal: Option<ApprovalDecisionJournalStore>) -> Self {
        Self {
            service: PermissionsService::new(fence),
            pending: Vec::new(),
            journal: Arc::new(Mutex::new(JournalState::open(journal))),
        }
    }

    pub const fn service(&self) -> &PermissionsService {
        &self.service
    }

    pub fn pending(&self) -> &[PendingApproval] {
        &self.pending
    }

    fn journal(&self) -> std::sync::MutexGuard<'_, JournalState> {
        self.journal.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The decision state recorded for `request` in this run.
    pub fn decision_state(&self, request: &ApprovalRequestId) -> Option<DecisionState> {
        self.journal().states.get(request).cloned()
    }

    /// The unresolved decision journaled for `request`, from this run or an earlier one.
    pub fn journaled(&self, request: &ApprovalRequestId) -> Option<PersistedDecisionRecord> {
        self.journal().restored.get(request).cloned()
    }

    /// Whether the journal on disk could not be read at start.
    pub fn journal_unreadable(&self) -> bool {
        self.journal().unreadable
    }

    /// The oldest request of `session` waiting for the user.
    pub fn first_for(&self, session: &SessionId) -> Option<&PendingApproval> {
        self.pending.iter().find(|pending| &pending.session == session)
    }

    /// The pending request `request`.
    pub fn get(&self, request: &ApprovalRequestId) -> Option<&PendingApproval> {
        self.pending.iter().find(|pending| &pending.request == request)
    }

    /// Shows a request. A request whose facts name a directory target can only be decided through
    /// the directory-write path, which re-checks the target's identity.
    pub fn ask(
        &mut self,
        request: ApprovalRequestId,
        session: SessionId,
        facts: ApprovalFacts,
        title: String,
        fence: EpochFence,
        clock: &dyn ClockPort,
    ) -> Result<(), ApprovalError> {
        let fingerprint = canonical_permission_fingerprint(&facts);
        let kind = if facts.target_identity.is_some() { RequestKind::DirectoryWrite } else { RequestKind::Generic };
        let asked = PermissionsCommand::Asked { request: request.clone(), fingerprint, fence: fence.clone(), kind };
        self.service.handle(asked, &NoPorts, clock)?;
        self.pending.retain(|pending| pending.request != request);
        self.pending.push(PendingApproval { request, session, facts, title, fingerprint, fence, origin: None });
        Ok(())
    }

    /// The engine no longer waits for `request`: it was answered, here or by another client.
    pub fn settled_by_engine(&mut self, request: &ApprovalRequestId) {
        self.pending.retain(|pending| &pending.request != request);
    }

    /// Records where the pending `request` came from.
    pub fn bind_origin(&mut self, request: &ApprovalRequestId, origin: Option<ApprovalOrigin>) {
        if let Some(pending) = self.pending.iter_mut().find(|pending| &pending.request == request) {
            pending.origin = origin;
        }
    }

    fn mint_decision(ids: &dyn IdMintPort) -> Result<DecisionId, ApprovalError> {
        let minted = ids.mint_request_id().map_err(|_| ApprovalError::NoDecisionId)?;
        let suffix = minted.as_str().strip_prefix("req").unwrap_or(minted.as_str());
        DecisionId::new(format!("dec{suffix}")).map_err(|_| ApprovalError::NoDecisionId)
    }

    /// Decides the card `target` a window drew. The decision id of an unconfirmed earlier decision on
    /// the request (from this run or journaled by an earlier one) is reused, so retrying replays it
    /// instead of being refused as a second decision. Directory writes go through the identity
    /// re-check, fence grant and folder rule; every other remembered decision is saved as the V1
    /// capability rule of its exact call before the single `once` reply.
    #[allow(clippy::too_many_arguments, reason = "one decision is these facts together")]
    pub fn decide(
        &mut self,
        target: &PresentedApproval,
        choice: ApprovalChoice,
        context: &DecisionContext,
        stores: &DecisionStores<'_>,
        clock: &dyn ClockPort,
        ids: &dyn IdMintPort,
    ) -> Result<Option<ApprovalReceipt>, ApprovalError> {
        let pending = self.get(&target.request).cloned().ok_or(ApprovalError::Unknown)?;
        if pending.fingerprint != target.fingerprint {
            return Err(PermissionsError::FingerprintMismatch.into());
        }
        if &target.fence != self.service.fence() {
            return Err(PermissionsError::StaleFence.into());
        }
        let fence = target.fence.clone();
        let unresolved = self.journal().unresolved(&pending.request, &fence).cloned();
        let ports = DeskPorts {
            stores: stores.policy,
            facts: pending.facts.clone(),
            fingerprint: pending.fingerprint,
            account: context.account.clone(),
            saved_at: SavedAt::from_utc(clock.now_utc()),
            replies: stores.replies.cloned(),
            journal: Arc::clone(&self.journal),
            reject_decision: None,
        };
        let result = match choice {
            ApprovalChoice::Deny => {
                let reject_decision = match unresolved {
                    Some(record) if matches!(record.kind, PersistedDecisionKind::Allow { .. }) => {
                        return Err(PermissionsError::DecisionPendingReconciliation.into());
                    }
                    Some(record) => record.decision_id,
                    None => Self::mint_decision(ids)?,
                };
                let ports = DeskPorts { reject_decision: Some(reject_decision), ..ports };
                let reject = PermissionsCommand::Reject { request: pending.request.clone(), fence };
                self.service.handle(reject, &ports, clock).map(|_| None)
            }
            ApprovalChoice::Once | ApprovalChoice::Always { .. } => {
                let scope = match choice {
                    ApprovalChoice::Always { project, workspace_key } => {
                        ApprovalScope::Project { project_id: project, workspace_key }
                    }
                    _ => ApprovalScope::Once,
                };
                let awaiting = self.service.snapshot().awaiting.get(&pending.request).map(|a| a.decision_id.clone());
                let decision = match (awaiting, unresolved) {
                    (Some(decision), _) => decision,
                    (None, Some(record)) => match record.kind {
                        PersistedDecisionKind::Allow { scope: journaled } if journaled == scope => record.decision_id,
                        _ => return Err(PermissionsError::DecisionPendingReconciliation.into()),
                    },
                    (None, None) => Self::mint_decision(ids)?,
                };
                if pending.facts.target_identity.is_some() {
                    let decision = DirectoryWriteDecision {
                        request: &pending.request,
                        decision: &decision,
                        facts: &pending.facts,
                        scope: &scope,
                        fence: &fence,
                    };
                    self.service
                        .decide_directory_write(&decision, stores.protected, &ports, stores.directory, clock)
                        .map(Some)
                } else {
                    let command = PermissionsCommand::Decide {
                        request: pending.request.clone(),
                        decision,
                        fingerprint: pending.fingerprint,
                        scope,
                        fence,
                    };
                    self.service.handle(command, &ports, clock)
                }
            }
        };
        let receipt = result?;
        self.pending.retain(|other| other.request != pending.request);
        Ok(receipt)
    }

    /// The account, engine generation or workspace changed: nothing shown before can be decided, and
    /// no unresolved decision of the earlier identity is replayed.
    pub fn fence_advanced(&mut self, fence: EpochFence, clock: &dyn ClockPort) {
        let ports = JournalOnly { journal: Arc::clone(&self.journal) };
        // Advancing the fence cannot fail.
        self.service.handle(PermissionsCommand::FenceAdvanced(fence.clone()), &ports, clock).ok();
        self.journal().fence_advanced(&fence);
        self.pending.clear();
    }
}

/// The permissions ports of one decision.
struct DeskPorts<'a> {
    stores: &'a PolicyJsonStores,
    facts: ApprovalFacts,
    fingerprint: PermissionFingerprint,
    account: Option<AccountId>,
    saved_at: SavedAt,
    replies: Option<Arc<dyn ApprovalReplyPort>>,
    journal: Arc<Mutex<JournalState>>,
    /// The id a rejection is journaled under while its reply is unconfirmed.
    reject_decision: Option<DecisionId>,
}

impl codepuppy_permissions::Ports for DeskPorts<'_> {
    fn persist_policy(
        &self,
        scope: &ApprovalScope,
        fingerprint: &PermissionFingerprint,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        if *fingerprint != self.fingerprint {
            return Err(MutationFailure::definite(StorageFailure::Other));
        }
        let Some(partition) = partition_of(scope, self.account.as_ref()) else { return Ok(()) };
        // Only what V1 can state is saved: a shell command as its exact command line. A call the
        // document cannot hold is refused rather than widened to the whole tool.
        let rules = persistable_rules_for_call(&self.facts, self.saved_at.clone())
            .map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        persist_rules(self.stores, &partition, rules)
    }

    fn reply_once(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>> {
        match &self.replies {
            Some(replies) => replies.reply_once(request, fence),
            None => Err(MutationFailure::definite(PermissionsError::ReplyRefused)),
        }
    }

    fn reply_reject(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>> {
        match &self.replies {
            Some(replies) => replies.reply_reject(request, fence),
            None => Err(MutationFailure::definite(PermissionsError::ReplyRefused)),
        }
    }

    fn record_decision_state(
        &self,
        request: &ApprovalRequestId,
        state: &DecisionState,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let mut journal = self.journal.lock().unwrap_or_else(PoisonError::into_inner);
        journal.record(request, state, self.reject_decision.as_ref())
    }
}

/// Ports of a command that reaches neither the policy nor the engine (asking).
struct NoPorts;

impl codepuppy_permissions::Ports for NoPorts {
    fn persist_policy(
        &self,
        _: &ApprovalScope,
        _: &PermissionFingerprint,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        Err(MutationFailure::definite(StorageFailure::Other))
    }

    fn reply_once(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<PermissionsError>> {
        Err(MutationFailure::definite(PermissionsError::ReplyRefused))
    }

    fn reply_reject(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<PermissionsError>> {
        Err(MutationFailure::definite(PermissionsError::ReplyRefused))
    }

    fn record_decision_state(
        &self,
        _: &ApprovalRequestId,
        _: &DecisionState,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        Err(MutationFailure::definite(StorageFailure::Other))
    }
}

/// Fencing out only clears awaited decisions in the journal.
struct JournalOnly {
    journal: Arc<Mutex<JournalState>>,
}

impl codepuppy_permissions::Ports for JournalOnly {
    fn persist_policy(
        &self,
        _: &ApprovalScope,
        _: &PermissionFingerprint,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        Err(MutationFailure::definite(StorageFailure::Other))
    }

    fn reply_once(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<PermissionsError>> {
        Err(MutationFailure::definite(PermissionsError::ReplyRefused))
    }

    fn reply_reject(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<PermissionsError>> {
        Err(MutationFailure::definite(PermissionsError::ReplyRefused))
    }

    fn record_decision_state(
        &self,
        request: &ApprovalRequestId,
        state: &DecisionState,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let mut journal = self.journal.lock().unwrap_or_else(PoisonError::into_inner);
        journal.record(request, state, None)
    }
}
