//! Conversation page binding: the session projection as the conversation page shows it and the
//! translation between the page's scroll position and the anchor the session domain keeps. It
//! decides nothing; the approval card it shows is the approval desk's.

use codepuppy_contracts::entities::SessionId;
use codepuppy_permissions::can_remember;
use codepuppy_permissions::fingerprint::classify_risk;
use codepuppy_session::SubmissionState as SessionSubmission;
use codepuppy_session::timeline::{ExecutionStatus, MessageRole, PartContent};
use codepuppy_session::tool_display::{ToolCallStatus, ToolProvenance};
use codepuppy_session::{DraftKey, ScrollAnchor, Snapshot as SessionSnapshot, TranscriptPrefetchState};
use feature_conversation::{
    AttachmentChipView, ChipStatus, ExecutionView, InlineApprovalView, ProvenanceView, QueuedPromptView,
    SubmissionState, TimelineAnchor, TimelineItemView, ToolCardView, ToolStatusView, ViewProps,
};

use crate::application::approval_desk::PendingApproval;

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
        Some(SessionSubmission::Sending) => SubmissionState::Sending,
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
