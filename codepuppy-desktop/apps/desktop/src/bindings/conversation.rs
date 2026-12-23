//! Conversation page binding: the session projection as the conversation page shows it and the
//! translation between the page's scroll position and the anchor the session domain keeps. It
//! decides nothing; the approval card it shows is the approval desk's.

use std::collections::BTreeSet;
use std::path::Path;

use codepuppy_contracts::entities::{CanonicalDirectory, PartId, SessionId, ToolOrigin};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::session::{ElicitationField, ElicitationFieldKind};
use codepuppy_permissions::can_remember;
use codepuppy_permissions::fingerprint::classify_risk;
use codepuppy_session::SubmissionState as SessionSubmission;
use codepuppy_session::timeline::{ExecutionStatus, MessageRole, PartContent};
use codepuppy_session::tool_display::{ToolCallStatus, ToolDisplaySnapshotV1, ToolProvenance};
use codepuppy_session::{
    AttachmentRef, DraftKey, Elicitation, ElicitationState, ScrollAnchor, Snapshot as SessionSnapshot,
    TranscriptPrefetchState,
};
use feature_conversation::{
    AttachmentChipView, ChatView, ChipStatus, ElicitationControl, ElicitationFieldView, ElicitationStatus,
    ElicitationView, ExecutionView, InlineApprovalView, ProvenanceView, QueuedPromptView, SubmissionState,
    TimelineAnchor, TimelineItemView, ToolCardView, ToolStatusView, ViewProps,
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

/// The `file://` address of an absolute path: `/work/图 1.png` is `file:///work/%E5%9B%BE%201.png`,
/// `C:\work\a.png` is `file:///C:/work/a.png` and `\\server\share\a.png` is
/// `file://server/share/a.png`.
fn file_url(path: &str) -> String {
    let plain = if path.starts_with('/') { path.to_owned() } else { path.replace('\\', "/") };
    let lead = match plain.as_str() {
        share if share.starts_with("//") => "file:",
        rooted if rooted.starts_with('/') => "file://",
        _ => "file:///",
    };
    let mut url = String::from(lead);
    for byte in plain.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

/// The attachment that names the file at the absolute `path`. What kind of file it is follows from
/// its name.
pub fn file_attachment(path: &Path) -> AttachmentRef {
    AttachmentRef {
        mime: String::new(),
        url: file_url(&path.to_string_lossy()),
        filename: path.file_name().map(|name| name.to_string_lossy().into_owned()),
    }
}

/// Which tool cards of a window are open: what the settings say of commands and file edits, but for the
/// cards the window turned over.
#[derive(Clone, Copy, Debug)]
pub struct ToolCardFolds<'a> {
    pub shell_expanded: bool,
    pub edit_expanded: bool,
    pub turned: &'a BTreeSet<PartId>,
}

impl ToolCardFolds<'_> {
    /// Whether the card of the call `id` is open; `None` for a tool whose cards do not fold.
    fn expanded(&self, id: &PartId, tool: &ToolDisplaySnapshotV1) -> Option<bool> {
        if tool.origin != ToolOrigin::Builtin {
            return None;
        }
        let by_default = match tool.canonical_id.as_str().rsplit(':').next()? {
            "shell" | "bash" => self.shell_expanded,
            "edit" | "write" | "patch" | "apply_patch" | "multiedit" => self.edit_expanded,
            _ => return None,
        };
        Some(by_default != self.turned.contains(id))
    }
}

/// The part the row `item` of the page shows, when it is a tool call.
pub fn tool_call_at(session: &SessionSnapshot, id: &SessionId, item: usize) -> Option<PartId> {
    let part = session.timeline(id)?.messages().iter().flat_map(|message| &message.parts).nth(item)?;
    matches!(part.content, PartContent::ToolCall(_)).then(|| part.id.clone())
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
                    expanded: None,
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

/// Folds the tool cards of the page of the chat `id`, which shows one row per part.
pub fn fold_cards(page: &mut ViewProps, session: &SessionSnapshot, id: &SessionId, folds: ToolCardFolds<'_>) {
    let messages = session.timeline(id).map_or(&[][..], |timeline| timeline.messages());
    for (part, row) in messages.iter().flat_map(|message| &message.parts).zip(&mut page.timeline) {
        if let (PartContent::ToolCall(call), TimelineItemView::ToolCard(card)) = (&part.content, row) {
            card.expanded = folds.expanded(&part.id, &call.display);
        }
    }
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

/// The past chats of `directory` that `query` leaves, the one used last first. One without a name is
/// called `untitled`.
pub fn past_chats(
    session: &SessionSnapshot,
    directory: &CanonicalDirectory,
    query: &str,
    untitled: &str,
) -> Vec<ChatView> {
    let chats = session.chats_in(directory, query).into_iter();
    chats
        .map(|chat| ChatView { session: chat.session, title: chat.title.unwrap_or_else(|| untitled.to_owned()) })
        .collect()
}

/// What `field` of `asked` is filled in with; `None` for a kind this build does not know.
fn elicitation_control(asked: &Elicitation, field: &ElicitationField) -> Option<ElicitationControl> {
    let typed = || asked.typed(&field.key).to_owned();
    Some(match &field.kind {
        ElicitationFieldKind::Text { .. } | ElicitationFieldKind::Number { .. } => {
            ElicitationControl::Typed { text: typed() }
        }
        ElicitationFieldKind::Boolean { .. } => ElicitationControl::Switch { on: asked.is_on(&field.key) },
        ElicitationFieldKind::SingleSelect { options, allow_custom, .. }
        | ElicitationFieldKind::MultiSelect { options, allow_custom, .. } => ElicitationControl::Options {
            options: options
                .iter()
                .map(|option| {
                    let label = match &option.description {
                        Some(description) => format!("{}：{description}", option.label),
                        None => option.label.clone(),
                    };
                    (label, asked.is_picked(&field.key, &option.value))
                })
                .collect(),
            own: allow_custom.then(typed),
        },
        ElicitationFieldKind::External { url } => ElicitationControl::Page { url: url.clone() },
        ElicitationFieldKind::Unsupported => return None,
    })
}

fn elicitation(asked: &Elicitation) -> ElicitationView {
    let fields = asked.active().into_iter().filter_map(|(index, field)| {
        Some(ElicitationFieldView {
            index,
            title: field.title.clone().unwrap_or_else(|| field.key.clone()),
            help: field.description.clone(),
            required: field.required,
            control: elicitation_control(asked, field)?,
        })
    });
    ElicitationView {
        title: asked.prompt.title.clone(),
        fields: fields.collect(),
        complete: asked.answer().is_some(),
        status: match asked.state {
            ElicitationState::Waiting => ElicitationStatus::Open { refused: false },
            ElicitationState::Refused => ElicitationStatus::Open { refused: true },
            ElicitationState::Settling => ElicitationStatus::Settling,
            ElicitationState::TimedOut => ElicitationStatus::TimedOut,
        },
    }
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
    props.tier = key.map_or(Some(PermissionTier::default()), |key| session.tier(key));
    props.elicitation = session.elicitation_in(id.as_ref()).map(elicitation);
    if let Some(key) = key
        && let Some(draft) = session.drafts.get(key)
    {
        props.draft = draft.text.clone();
        props.attachments = draft
            .attachments
            .iter()
            .map(|attachment| AttachmentChipView {
                name: attachment.filename.clone().unwrap_or_else(|| attachment.url.clone()),
                status: if session.media.is_reading(key, &attachment.url) {
                    ChipStatus::Reading
                } else {
                    chip_status(session.media.held_by(key, &attachment.url).map(|(_, entry)| &entry.state))
                },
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_path_becomes_the_file_url_the_engine_reads() {
        for (path, url) in [
            ("/work/图 1.png", "file:///work/%E5%9B%BE%201.png"),
            ("/work/a%20b\\c?#.txt", "file:///work/a%2520b%5Cc%3F%23.txt"),
            (r"C:\work\a b.mp4", "file:///C:/work/a%20b.mp4"),
            (r"\\server\share\a.png", "file://server/share/a.png"),
        ] {
            assert_eq!(file_url(path), url, "{path}");
        }
        let video = file_attachment(Path::new("/work/会议.mp4"));
        assert_eq!(video.filename.as_deref(), Some("会议.mp4"));
    }
}
