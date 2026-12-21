//! Conversation page binding: the session projection as the conversation page shows it, the
//! engine controls a session needs besides sending, and the approval desk that stands between the
//! engine's approval requests and the permissions domain.
//!
//! The desk owns the facts of every request the user is shown. A persistent decision is written to
//! the capability rules document first; only then does the permissions domain send the single
//! `once` reply (design §4.3). A directory write is decided only through the identity re-check.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use codepuppy_contracts::entities::{
    AccountId, ApprovalReceipt, ApprovalRequestId, ApprovalScope, CloudJobId, DecisionId, InboxItemId,
    PermissionFingerprint, ProjectId, SessionId, TurnId,
};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{EpochFence, MutationFailure};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_permissions::fingerprint::{ApprovalFacts, canonical_permission_fingerprint, classify_risk};
use codepuppy_permissions::rules::{
    AccountPartition, CapabilityRule, CapabilityRulesDocument, PolicyPartition, PolicySelector, RuleEffect,
    WorkspacePartition,
};
use codepuppy_permissions::{
    Command as PermissionsCommand, DecisionState, DomainError as PermissionsError, PermissionsService, RequestKind,
};
use codepuppy_session::timeline::{ExecutionStatus, MessageRole, PartContent};
use codepuppy_session::tool_display::{ToolCallStatus, ToolProvenance};
use codepuppy_session::{DockEffect, PrefetchEffect, SubmissionState as SessionSubmission};
use codepuppy_session::{
    DraftKey, MediaKind, PrefetchKey, SessionEffect, Snapshot as SessionSnapshot, TranscriptPrefetchState,
};
use codepuppy_storage::{PolicyDocument, PolicyJsonStores};
use feature_conversation::{
    AttachmentChipView, ChipStatus, ExecutionView, InlineApprovalView, ProvenanceView, QueuedPromptView,
    SubmissionState, TimelineItemView, ToolCardView, ToolStatusView, ViewProps,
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

/// Approval requests waiting for the user and the permissions domain that decides them.
pub struct ApprovalDesk {
    service: PermissionsService,
    pending: Vec<PendingApproval>,
    /// Durable decision states, in memory: the data root layout has no decision journal yet.
    decisions: Arc<Mutex<BTreeMap<ApprovalRequestId, DecisionState>>>,
    minted: u64,
}

/// Why a decision did not settle.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ApprovalError {
    #[error("no approval request has this id")]
    Unknown,
    #[error(transparent)]
    Permissions(#[from] PermissionsError),
}

impl ApprovalDesk {
    pub fn new(fence: EpochFence) -> Self {
        Self {
            service: PermissionsService::new(fence),
            pending: Vec::new(),
            decisions: Arc::new(Mutex::new(BTreeMap::new())),
            minted: 0,
        }
    }

    pub const fn service(&self) -> &PermissionsService {
        &self.service
    }

    pub fn pending(&self) -> &[PendingApproval] {
        &self.pending
    }

    /// The decision state recorded for `request`.
    pub fn decision_state(&self, request: &ApprovalRequestId) -> Option<DecisionState> {
        self.decisions.lock().ok().and_then(|states| states.get(request).cloned())
    }

    /// The oldest request of `session` waiting for the user.
    pub fn first_for(&self, session: &SessionId) -> Option<&PendingApproval> {
        self.pending.iter().find(|pending| &pending.session == session)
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
        let asked = PermissionsCommand::Asked { request: request.clone(), fingerprint, fence, kind };
        self.service.handle(asked, &NoPorts, clock)?;
        self.pending.retain(|pending| pending.request != request);
        self.pending.push(PendingApproval { request, session, facts, title, fingerprint });
        Ok(())
    }

    /// Decides the oldest request of `session`. Directory writes are refused here: they go through
    /// [`PermissionsService::decide_directory_write`].
    pub fn decide(
        &mut self,
        session: &SessionId,
        choice: ApprovalChoice,
        context: &DecisionContext,
        stores: &PolicyJsonStores,
        replies: Option<&Arc<dyn ApprovalReplyPort>>,
        clock: &dyn ClockPort,
    ) -> Result<Option<ApprovalReceipt>, ApprovalError> {
        let pending = self.first_for(session).cloned().ok_or(ApprovalError::Unknown)?;
        let ports = DeskPorts {
            stores,
            facts: pending.facts.clone(),
            fingerprint: pending.fingerprint,
            account: context.account.clone(),
            replies: replies.cloned(),
            decisions: Arc::clone(&self.decisions),
        };
        let fence = self.service.fence().clone();
        let result = match choice {
            ApprovalChoice::Deny => {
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
                self.minted += 1;
                let decision = DecisionId::new(format!("dec_desk_{}", self.minted))
                    .map_err(|_| ApprovalError::Permissions(PermissionsError::DecisionReused))?;
                let command = PermissionsCommand::Decide {
                    request: pending.request.clone(),
                    decision,
                    fingerprint: pending.fingerprint,
                    scope,
                    fence,
                };
                self.service.handle(command, &ports, clock)
            }
        };
        let receipt = result?;
        self.pending.retain(|other| other.request != pending.request);
        Ok(receipt)
    }

    /// The account, engine generation or workspace changed: nothing shown before can be decided.
    pub fn fence_advanced(&mut self, fence: EpochFence, clock: &dyn ClockPort) {
        let decisions = Arc::clone(&self.decisions);
        let ports = JournalOnly { decisions };
        // Advancing the fence cannot fail.
        self.service.handle(PermissionsCommand::FenceAdvanced(fence), &ports, clock).ok();
        self.pending.clear();
    }
}

/// The permissions ports of one decision.
struct DeskPorts<'a> {
    stores: &'a PolicyJsonStores,
    facts: ApprovalFacts,
    fingerprint: PermissionFingerprint,
    account: Option<AccountId>,
    replies: Option<Arc<dyn ApprovalReplyPort>>,
    decisions: Arc<Mutex<BTreeMap<ApprovalRequestId, DecisionState>>>,
}

fn record(
    decisions: &Mutex<BTreeMap<ApprovalRequestId, DecisionState>>,
    request: &ApprovalRequestId,
    state: &DecisionState,
) -> Result<(), MutationFailure<StorageFailure>> {
    let mut states = decisions.lock().map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
    states.insert(request.clone(), state.clone());
    Ok(())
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
        let workspace = match scope {
            ApprovalScope::Project { project_id, .. } => WorkspacePartition::Project { project_id: project_id.clone() },
            ApprovalScope::User => WorkspacePartition::UserGlobal,
            ApprovalScope::Once | ApprovalScope::Session => return Ok(()),
        };
        let account = match &self.account {
            Some(account_id) => AccountPartition::Account { account_id: account_id.clone() },
            None => AccountPartition::Anonymous,
        };
        let partition = PolicyPartition { account, workspace };
        let mut document = match self.stores.read(PolicyDocument::CapabilityRules).map_err(MutationFailure::definite)? {
            RawReadOutcome::Missing => CapabilityRulesDocument::default(),
            // A document this build cannot read is never overwritten.
            RawReadOutcome::Bytes(bytes) => {
                CapabilityRulesDocument::decode(&bytes).map_err(|_| MutationFailure::definite(StorageFailure::Other))?
            }
        };
        let rule = CapabilityRule {
            selector: PolicySelector::Tool(self.facts.canonical_tool_id.clone()),
            effect: RuleEffect::Allow,
            binding_evidence_digest: self.facts.binding_evidence_digest,
        };
        document.upsert(&partition, rule).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        let bytes = serde_json::to_vec(&document).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        self.stores.commit(PolicyDocument::CapabilityRules, &bytes)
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
        record(&self.decisions, request, state)
    }
}

/// Ports of a command that reaches neither the policy nor the engine (asking, fencing out).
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
    decisions: Arc<Mutex<BTreeMap<ApprovalRequestId, DecisionState>>>,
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
        record(&self.decisions, request, state)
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
        // A directory write is remembered only through its own identity-checked path.
        allow_always: pending.facts.target_identity.is_none(),
    });
    props
}
