//! Conversation page binding: the session projection as the conversation page shows it, the
//! engine controls a session needs besides sending, and the approval desk that stands between the
//! engine's approval requests and the permissions domain.
//!
//! The desk owns the facts of every request the user is shown. A persistent decision is written to
//! the capability rules document first; only then does the permissions domain send the single
//! `once` reply (design §4.3). A directory write is decided only through the identity re-check.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use crate::bindings::local::{partition_of, persist_rules};
use codepuppy_contracts::entities::{
    AccountId, ApprovalReceipt, ApprovalRequestId, ApprovalScope, CloudJobId, DecisionId, InboxItemId,
    PermissionFingerprint, ProjectId, SessionId, TurnId,
};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{EpochFence, MutationFailure, UtcTimestamp};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_permissions::directory_fence::{DirectoryApprovalPorts, DirectoryWriteDecision, ProtectedRoots};
use codepuppy_permissions::fingerprint::{ApprovalFacts, canonical_permission_fingerprint, classify_risk};
use codepuppy_permissions::rules::{SavedAt, persistable_rules_for_call};
use codepuppy_permissions::{
    Command as PermissionsCommand, DecisionState, DomainError as PermissionsError, PermissionsService, RequestKind,
};
use codepuppy_session::timeline::{ExecutionStatus, MessageRole, PartContent};
use codepuppy_session::tool_display::{ToolCallStatus, ToolProvenance};
use codepuppy_session::{DockEffect, PrefetchEffect, SubmissionState as SessionSubmission};
use codepuppy_session::{
    DraftKey, MediaKind, PrefetchKey, SessionEffect, Snapshot as SessionSnapshot, TranscriptPrefetchState,
};
use codepuppy_storage::{
    ApprovalDecisionJournalStore, PersistedDecisionKind, PersistedDecisionRecord, PersistedDecisionState,
    PolicyJsonStores,
};

use codepuppy_session::ScrollAnchor;
use feature_conversation::{
    AttachmentChipView, ChipStatus, ExecutionView, InlineApprovalView, ProvenanceView, QueuedPromptView,
    SubmissionState, TimelineAnchor, TimelineItemView, ToolCardView, ToolStatusView, ViewProps,
};

/// One engine control the session domain or the page asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineControl {
    /// Stop the running turn.
    Interrupt { session: SessionId, turn: Option<TurnId> },
    /// Let a queued follow-up steer the running turn.
    SetDelivery { session: SessionId, item: InboxItemId, delivery: PromptDelivery },
    /// Withdraw a queued follow-up before it is delivered.
    CancelQueued { session: SessionId, item: InboxItemId },
    /// Start transcribing an attached audio or video file (#233).
    StartTranscript { key: PrefetchKey, kind: MediaKind, url: String },
    /// Stop the transcript of a file no draft holds any more.
    CancelTranscript { key: PrefetchKey, job: Option<CloudJobId> },
}

/// Why an engine control did not take effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ControlFailure {
    #[error("the engine refused the request")]
    Refused,
    #[error("the request was sent but its effect is not confirmed")]
    Unconfirmed,
    #[error("no engine is connected")]
    EngineOffline,
}

/// The engine controls a session needs besides sending.
pub trait EngineControlPort: Send + Sync {
    fn control(&self, request: &EngineControl) -> Result<(), ControlFailure>;
}

/// The engine's approval replies. A persistent scope never reaches the engine as `always`.
pub trait ApprovalReplyPort: Send + Sync {
    fn reply_once(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>>;
    fn reply_reject(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>>;
}

/// The engine control for each piece of work the session domain handed back.
pub fn controls_of(effects: Vec<SessionEffect>) -> Vec<EngineControl> {
    effects
        .into_iter()
        .map(|effect| match effect {
            SessionEffect::Dock(DockEffect::Interrupt { session, turn_id }) => {
                EngineControl::Interrupt { session, turn: turn_id }
            }
            SessionEffect::Dock(DockEffect::SetDelivery { session, item, delivery }) => {
                EngineControl::SetDelivery { session, item, delivery }
            }
            SessionEffect::Prefetch(PrefetchEffect::Start { key, kind, url }) => {
                EngineControl::StartTranscript { key, kind, url }
            }
            SessionEffect::Prefetch(PrefetchEffect::Cancel { key, job_id }) => {
                EngineControl::CancelTranscript { key, job: job_id }
            }
        })
        .collect()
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
}

impl PendingApproval {
    /// What a card drawn for this request decides.
    pub fn presented(&self) -> PresentedApproval {
        PresentedApproval {
            request: self.request.clone(),
            fingerprint: self.fingerprint,
            fence: self.fence.clone(),
            directory_write: self.facts.target_identity.is_some(),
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
}

/// How the user answered a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalChoice {
    Once,
    /// Remembered for the project of the chat's workspace.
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

/// Whether "always" can be remembered for these facts: a shell command saved as its exact command
/// line, or a directory write saved as its folder. Anything else is never widened to a whole tool,
/// so the card does not offer it.
pub fn can_remember(facts: &ApprovalFacts) -> bool {
    facts.target_identity.is_some()
        || persistable_rules_for_call(facts, SavedAt::from_utc(UtcTimestamp::from_epoch_millis(0))).is_ok()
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
        self.pending.push(PendingApproval { request, session, facts, title, fingerprint, fence });
        Ok(())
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

const fn provenance(provenance: ToolProvenance) -> ProvenanceView {
    match provenance {
        ToolProvenance::CodepuppyCloud => ProvenanceView::CodepuppyCloud,
        ToolProvenance::Builtin => ProvenanceView::Builtin,
        ToolProvenance::Connector => ProvenanceView::Connector,
        ToolProvenance::ThirdParty => ProvenanceView::ThirdParty,
    }
}

const fn tool_status(status: ToolCallStatus) -> ToolStatusView {
    match status {
        ToolCallStatus::Pending | ToolCallStatus::Running => ToolStatusView::Running,
        ToolCallStatus::Completed => ToolStatusView::Done,
        ToolCallStatus::Error => ToolStatusView::Error,
    }
}

fn chip_status(state: Option<&TranscriptPrefetchState>) -> ChipStatus {
    match state {
        None => ChipStatus::Plain,
        Some(TranscriptPrefetchState::Queued) => ChipStatus::Reading,
        Some(TranscriptPrefetchState::Transcribing { .. }) => ChipStatus::Transcribing,
        Some(TranscriptPrefetchState::Ready { .. }) => ChipStatus::TranscriptReady,
        Some(TranscriptPrefetchState::Failed { .. }) => ChipStatus::TranscriptFailed,
    }
}

fn timeline_items(session: &SessionSnapshot, id: &SessionId) -> Vec<TimelineItemView> {
    let Some(timeline) = session.timeline(id) else { return Vec::new() };
    let mut items = Vec::new();
    for message in timeline.messages() {
        for part in &message.parts {
            let item = match &part.content {
                PartContent::Text(text) => match message.role {
                    MessageRole::User => TimelineItemView::UserText { text: text.text.clone() },
                    MessageRole::Assistant => TimelineItemView::AssistantText { text: text.text.clone() },
                },
                PartContent::Reasoning(reasoning) => TimelineItemView::Reasoning { summary: reasoning.summary.clone() },
                PartContent::ToolCall(call) => TimelineItemView::ToolCard(ToolCardView {
                    title: call.display.title.clone(),
                    summary: (!call.display.is_metadata_only() && !call.display.summary.is_empty())
                        .then(|| call.display.summary.clone()),
                    provenance: provenance(call.display.provenance()),
                    risk: call.display.risk,
                    status: tool_status(call.display.status),
                }),
                PartContent::Attachment(attachment) => TimelineItemView::Attachment(AttachmentChipView {
                    name: attachment.filename.clone().unwrap_or_else(|| attachment.url.clone()),
                    status: ChipStatus::Plain,
                }),
                PartContent::ArtifactReceipt(receipt) => {
                    TimelineItemView::Artifact { label: receipt.label.clone(), preview: receipt.preview.clone() }
                }
                PartContent::CompactionSummary(summary) => {
                    TimelineItemView::CompactionSummary { summary: summary.summary.clone() }
                }
                PartContent::TurnError(error) => TimelineItemView::TurnError { message: error.message.clone() },
            };
            items.push(item);
        }
    }
    items
}

/// Nominal height of one virtual timeline row. The session domain keeps a pinned position as a
/// message and a pixel offset from its top; the page moves by whole rows, so a row inside a message
/// is kept as that many rows of this height above the viewport.
pub const TIMELINE_ROW_PX: i32 = 24;

/// Index of the first page row of each message, in timeline order (one row per part).
fn first_rows(
    session: &SessionSnapshot,
    id: &SessionId,
) -> Vec<(codepuppy_contracts::entities::MessageId, usize, usize)> {
    let Some(timeline) = session.timeline(id) else { return Vec::new() };
    let mut first = 0;
    timeline
        .messages()
        .iter()
        .map(|message| {
            let row = (message.id.clone(), first, message.parts.len());
            first += message.parts.len();
            row
        })
        .collect()
}

/// Where the page starts for the anchor the session domain keeps for one window. A pinned message
/// that left the timeline follows the tail again.
pub fn page_anchor(session: &SessionSnapshot, id: &SessionId, anchor: &ScrollAnchor) -> TimelineAnchor {
    let ScrollAnchor::PinnedMessage { message_id, offset_px } = anchor else { return TimelineAnchor::FollowTail };
    let Some((_, first, parts)) = first_rows(session, id).into_iter().find(|(message, ..)| message == message_id)
    else {
        return TimelineAnchor::FollowTail;
    };
    let rows = usize::try_from(offset_px.saturating_neg() / TIMELINE_ROW_PX).unwrap_or(0);
    TimelineAnchor::Pinned { item: first + rows.min(parts.saturating_sub(1)) }
}

/// The anchor the session domain keeps for a page position: the message of the first row in view
/// and how many rows of it are above the viewport.
pub fn session_anchor(session: &SessionSnapshot, id: &SessionId, anchor: TimelineAnchor) -> ScrollAnchor {
    let TimelineAnchor::Pinned { item } = anchor else { return ScrollAnchor::FollowTail };
    first_rows(session, id).into_iter().find(|(_, first, parts)| item >= *first && item < first + parts).map_or(
        ScrollAnchor::FollowTail,
        |(message_id, first, _)| {
            let rows = i32::try_from(item - first).unwrap_or(i32::MAX / TIMELINE_ROW_PX);
            ScrollAnchor::PinnedMessage { message_id, offset_px: -(rows.saturating_mul(TIMELINE_ROW_PX)) }
        },
    )
}

/// The conversation page of the chat `key` composes in.
pub fn props(
    session: &SessionSnapshot,
    key: Option<&DraftKey>,
    approval: Option<&PendingApproval>,
    preedit: Option<String>,
    show_reasoning: bool,
) -> ViewProps {
    let id = key.and_then(|key| key.session.clone());
    let mut props = ViewProps::new(id.clone());
    props.show_reasoning_summaries = show_reasoning;
    props.preedit = preedit;
    if let Some(key) = key
        && let Some(draft) = session.drafts.get(key)
    {
        props.draft = draft.text.clone();
        props.attachments = draft
            .attachments
            .iter()
            .map(|attachment| AttachmentChipView {
                name: attachment.filename.clone().unwrap_or_else(|| attachment.url.clone()),
                status: chip_status(session.media.held_by(key, &attachment.url).map(|(_, entry)| &entry.state)),
            })
            .collect();
    }
    props.submission = match key.and_then(|key| session.latest_submission(key)).map(|record| record.state) {
        Some(SessionSubmission::Unconfirmed { .. }) => SubmissionState::Reconciling,
        Some(SessionSubmission::Rejected { .. }) => SubmissionState::Refused,
        None => SubmissionState::Idle,
    };
    if let Some(id) = &id {
        props.timeline = timeline_items(session, id);
        if let Some(timeline) = session.timeline(id) {
            props.execution = match timeline.status() {
                ExecutionStatus::Idle => ExecutionView::Idle,
                ExecutionStatus::Running { .. } => ExecutionView::Running,
                ExecutionStatus::Stopping => ExecutionView::Stopping,
                ExecutionStatus::Disconnected { pending_reconcile } => {
                    ExecutionView::Disconnected { pending_reconcile: *pending_reconcile }
                }
            };
            props.queued = timeline
                .dock()
                .queue()
                .iter()
                .map(|queued| QueuedPromptView {
                    id: queued.id.clone(),
                    text: queued.text.clone(),
                    delivery: queued.delivery,
                })
                .collect();
        }
    }
    props.approval = approval.map(|pending| InlineApprovalView {
        title: pending.title.clone(),
        scope_detail: pending
            .facts
            .workspace_directory
            .as_ref()
            .map_or_else(String::new, |directory| directory.as_str().to_owned()),
        risk: classify_risk(&pending.facts),
        // "Always" is offered only where it can be remembered without widening it.
        allow_always: can_remember(&pending.facts),
    });
    props
}
