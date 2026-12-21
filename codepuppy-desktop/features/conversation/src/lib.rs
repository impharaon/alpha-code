//! Conversation page: the session timeline, the non-modal approval bar, the queue dock and the
//! composer, as a pure view over the session projection.
//!
//! The timeline is a virtual list: only a window of [`VIEWPORT_ROWS`] rows is mounted, starting at
//! the scroll anchor. Mounted rows recycle a fixed set of slot keys (the row's position modulo the
//! window size), so a row keeps its keys while it stays in view. Approval requests show in a bar
//! under the timeline that never traps focus (#1478): the timeline, tabs and composer stay usable.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{InboxItemId, PreviewResourceRef, RiskClassification, SessionId};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_ui::{ActionListButton, ChoiceLabel, Command, Message, Node, Tone, UiIntent, risk_tone};

/// Rows of the timeline mounted at once.
pub const VIEWPORT_ROWS: usize = 24;
/// Composer attachment chips shown one by one; more are counted.
pub const MAX_CHIPS: usize = 8;

const ROOT: &str = "conversation/root";
const TIMELINE: &str = "conversation/timeline";
const QUEUE: &str = "conversation/queue";
const APPROVAL: &str = "conversation/approval";
const ATTACHMENTS: &str = "conversation/attachments";
const MORE_ATTACHMENTS: &str = "conversation/attachments-more";
/// Accessibility key of the composer; the shell routes typed text to it while focused.
pub const COMPOSER: &str = "conversation/composer";
const DOCK: &str = "conversation/dock";

/// Submission state as projected by the session domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmissionState {
    Idle,
    Sending,
    /// The outcome is unknown and is being reconciled read-only.
    Reconciling,
    Refused,
}

/// Whether the session runs a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionView {
    Idle,
    Running,
    /// A stop was requested and the turn has not ended yet.
    Stopping,
    /// The event stream is down; `pending_reconcile` while its history is being read again.
    Disconnected {
        pending_reconcile: bool,
    },
}

/// Where a tool comes from, as the host verified it (ADR-041).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProvenanceView {
    CodepuppyCloud,
    Builtin,
    Connector,
    ThirdParty,
}

impl ProvenanceView {
    const fn message(self) -> Message {
        match self {
            Self::CodepuppyCloud => Message::ToolProvenanceCloud,
            Self::Builtin => Message::ToolProvenanceBuiltin,
            Self::Connector => Message::ToolProvenanceConnector,
            Self::ThirdParty => Message::ToolProvenanceThirdParty,
        }
    }

    const fn tone(self) -> Tone {
        match self {
            Self::CodepuppyCloud => Tone::Info,
            Self::Builtin | Self::Connector => Tone::Neutral,
            Self::ThirdParty => Tone::Warning,
        }
    }
}

/// Where a tool call stands, as the session projection reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatusView {
    /// Not finished yet (waiting to start or running).
    Running,
    Done,
    Error,
}

impl ToolStatusView {
    const fn message(self) -> Message {
        match self {
            Self::Running => Message::ConversationToolRunning,
            Self::Done => Message::ConversationToolDone,
            Self::Error => Message::ConversationToolError,
        }
    }

    const fn tone(self) -> Tone {
        match self {
            Self::Running => Tone::Info,
            Self::Done => Tone::Success,
            Self::Error => Tone::Danger,
        }
    }
}

/// One tool call card. `summary` is `None` for a metadata-only card (third party or unverified).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCardView {
    pub title: String,
    pub summary: Option<String>,
    pub provenance: ProvenanceView,
    pub risk: RiskClassification,
    pub status: ToolStatusView,
}

/// What an attachment chip says about its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipStatus {
    /// An ordinary file, nothing pending.
    Plain,
    Reading,
    /// An audio or video transcript is being made (#233).
    Transcribing,
    TranscriptReady,
    /// The transcript failed; the file is still sent as is.
    TranscriptFailed,
}

/// One attached file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentChipView {
    pub name: String,
    pub status: ChipStatus,
}

/// One row of the timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimelineItemView {
    UserText {
        text: String,
    },
    AssistantText {
        text: String,
    },
    /// Hidden unless reasoning summaries are shown.
    Reasoning {
        summary: String,
    },
    ToolCard(ToolCardView),
    Attachment(AttachmentChipView),
    /// A produced file the user can reopen in the preview.
    Artifact {
        label: String,
        preview: PreviewResourceRef,
    },
    CompactionSummary {
        summary: String,
    },
    TurnError {
        message: String,
    },
}

/// Where the timeline is scrolled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimelineAnchor {
    #[default]
    FollowTail,
    /// The row at this index of [`ViewProps::timeline`] is the first in view.
    Pinned { item: usize },
}

/// One follow-up waiting in the session queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedPromptView {
    pub id: InboxItemId,
    pub text: String,
    pub delivery: PromptDelivery,
}

/// The approval request shown in the non-modal bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineApprovalView {
    pub title: String,
    pub scope_detail: String,
    pub risk: RiskClassification,
    pub allow_always: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub session: Option<SessionId>,
    pub timeline: Vec<TimelineItemView>,
    pub anchor: TimelineAnchor,
    pub show_reasoning_summaries: bool,
    pub execution: ExecutionView,
    pub queued: Vec<QueuedPromptView>,
    pub approval: Option<InlineApprovalView>,
    pub draft: String,
    /// The input method's open composition, shown after the draft and not part of it.
    pub preedit: Option<String>,
    pub attachments: Vec<AttachmentChipView>,
    pub submission: SubmissionState,
}

impl ViewProps {
    /// An empty conversation with nothing pending.
    pub fn new(session: Option<SessionId>) -> Self {
        Self {
            session,
            timeline: Vec::new(),
            anchor: TimelineAnchor::FollowTail,
            show_reasoning_summaries: false,
            execution: ExecutionView::Idle,
            queued: Vec::new(),
            approval: None,
            draft: String::new(),
            preedit: None,
            attachments: Vec::new(),
            submission: SubmissionState::Idle,
        }
    }

    fn can_send(&self) -> bool {
        self.submission == SubmissionState::Idle && !self.draft.trim().is_empty()
    }

    const fn running(&self) -> bool {
        matches!(self.execution, ExecutionView::Running)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalAnswer {
    AllowOnce,
    AllowAlways,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    EditDraft(String),
    /// Send with the user's follow-up preference.
    Send,
    /// Send while a turn runs, explicitly queued or steering it.
    SendWith(PromptDelivery),
    Stop,
    /// Check read-only whether the last send was accepted.
    ReconcileNow,
    SteerQueued(InboxItemId),
    /// Withdraw a queued follow-up before it is delivered.
    CancelQueued(InboxItemId),
    OpenPreview(PreviewResourceRef),
    AnswerApproval(ApprovalAnswer),
}

/// The keys one mounted timeline row uses.
struct SlotKeys {
    row: &'static str,
    header: &'static str,
    provenance: &'static str,
    risk: &'static str,
    status: &'static str,
    body: &'static str,
    detail: &'static str,
    actions: &'static str,
}

macro_rules! slot_keys {
    ($($slot:literal)+) => {
        [$(SlotKeys {
            row: concat!("conversation/item-", $slot),
            header: concat!("conversation/item-", $slot, ":header"),
            provenance: concat!("conversation/item-", $slot, ":provenance"),
            risk: concat!("conversation/item-", $slot, ":risk"),
            status: concat!("conversation/item-", $slot, ":status"),
            body: concat!("conversation/item-", $slot, ":body"),
            detail: concat!("conversation/item-", $slot, ":detail"),
            actions: concat!("conversation/item-", $slot, ":actions"),
        },)+]
    };
}

const SLOTS: [SlotKeys; VIEWPORT_ROWS] = slot_keys!(
    "00" "01" "02" "03" "04" "05" "06" "07" "08" "09" "10" "11"
    "12" "13" "14" "15" "16" "17" "18" "19" "20" "21" "22" "23"
);

/// The keys of one composer attachment chip.
struct ChipKeys {
    name: &'static str,
    status: &'static str,
}

macro_rules! chip_keys {
    ($($chip:literal)+) => {
        [$(ChipKeys {
            name: concat!("conversation/chip-", $chip),
            status: concat!("conversation/chip-", $chip, ":status"),
        },)+]
    };
}

const CHIPS: [ChipKeys; MAX_CHIPS] = chip_keys!("0" "1" "2" "3" "4" "5" "6" "7");

const PREVIEW_BUTTON: ActionListButton =
    ActionListButton { part: "open", message: Message::WorkspacePreviewLabel.key() };
const STEER_BUTTON: ActionListButton =
    ActionListButton { part: "steer", message: Message::ConversationSendSteer.key() };
const CANCEL_BUTTON: ActionListButton =
    ActionListButton { part: "cancel", message: Message::ConversationQueuedCancel.key() };
/// The buttons each queued follow-up carries, in this order.
const QUEUE_BUTTONS: [ActionListButton; 2] = [STEER_BUTTON, CANCEL_BUTTON];

/// The rows the timeline shows, in order: reasoning is left out unless summaries are shown.
fn visible(props: &ViewProps) -> Vec<(usize, &TimelineItemView)> {
    props
        .timeline
        .iter()
        .enumerate()
        .filter(|(_, item)| props.show_reasoning_summaries || !matches!(item, TimelineItemView::Reasoning { .. }))
        .collect()
}

/// The first shown row and the mounted rows. The window stays full whenever there are enough rows.
fn window<'a>(
    props: &ViewProps,
    rows: &'a [(usize, &'a TimelineItemView)],
) -> (usize, &'a [(usize, &'a TimelineItemView)]) {
    let last_full = rows.len().saturating_sub(VIEWPORT_ROWS);
    let start = match props.anchor {
        TimelineAnchor::FollowTail => last_full,
        TimelineAnchor::Pinned { item } => {
            rows.iter().position(|(index, _)| *index >= item).unwrap_or(last_full).min(last_full)
        }
    };
    let end = start.saturating_add(VIEWPORT_ROWS).min(rows.len());
    (start, rows.get(start..end).unwrap_or_default())
}

const fn slot(position: usize) -> &'static SlotKeys {
    &SLOTS[position % VIEWPORT_ROWS]
}

fn text_badge(key: &'static str, tone: Tone, text: &str) -> Node {
    Node::Badge { key, tone, label: ChoiceLabel::Text(text.to_owned()) }
}

fn message_badge(key: &'static str, tone: Tone, message: Message) -> Node {
    Node::Badge { key, tone, label: ChoiceLabel::Message(message.key()) }
}

/// The status badge of a chip, if its status has one.
fn chip_status(key: &'static str, status: ChipStatus) -> Option<Node> {
    match status {
        ChipStatus::Plain => None,
        ChipStatus::TranscriptFailed => Some(message_badge(key, Tone::Warning, Message::ConversationTranscriptFailed)),
        ChipStatus::Reading => Some(message_badge(key, Tone::Info, Message::ConversationAttachmentLoading)),
        ChipStatus::Transcribing => Some(message_badge(key, Tone::Info, Message::ConversationTranscriptLoading)),
        ChipStatus::TranscriptReady => Some(message_badge(key, Tone::Success, Message::ConversationTranscriptReady)),
    }
}

const fn chip_tone(status: ChipStatus) -> Tone {
    match status {
        ChipStatus::TranscriptFailed => Tone::Warning,
        ChipStatus::Plain | ChipStatus::Reading | ChipStatus::Transcribing | ChipStatus::TranscriptReady => {
            Tone::Neutral
        }
    }
}

fn row_node(keys: &'static SlotKeys, item: &TimelineItemView) -> Node {
    let text = |content: &str| Node::Text { key: keys.body, text: content.to_owned() };
    let children = match item {
        TimelineItemView::UserText { text: content }
        | TimelineItemView::AssistantText { text: content }
        | TimelineItemView::Reasoning { summary: content }
        | TimelineItemView::CompactionSummary { summary: content } => vec![text(content)],
        TimelineItemView::ToolCard(card) => {
            let header = Node::Row {
                key: keys.header,
                children: vec![
                    message_badge(keys.provenance, card.provenance.tone(), card.provenance.message()),
                    message_badge(keys.risk, risk_tone(card.risk), Message::risk(card.risk)),
                    message_badge(keys.status, card.status.tone(), card.status.message()),
                    text(&card.title),
                ],
            };
            let mut children = vec![header];
            if let Some(summary) = card.summary.as_deref().filter(|summary| !summary.is_empty()) {
                children.push(Node::Text { key: keys.detail, text: summary.to_owned() });
            }
            children
        }
        TimelineItemView::Attachment(chip) => {
            let mut children = vec![text_badge(keys.body, chip_tone(chip.status), &chip.name)];
            children.extend(chip_status(keys.detail, chip.status));
            children
        }
        TimelineItemView::Artifact { label, .. } => vec![Node::ActionList {
            key: keys.actions,
            label_message: Message::WorkspacePreviewLabel.key(),
            buttons: vec![PREVIEW_BUTTON],
            entries: vec![label.clone()],
            enabled: true,
        }],
        TimelineItemView::TurnError { message } => vec![
            message_badge(keys.header, Tone::Danger, Message::ConversationTurnError),
            Node::Text { key: keys.detail, text: message.clone() },
        ],
    };
    Node::Column { key: keys.row, children }
}

fn timeline_node(props: &ViewProps) -> Node {
    let rows = visible(props);
    let (start, mounted) = window(props, &rows);
    let items = mounted.iter().enumerate().map(|(offset, (_, item))| row_node(slot(start + offset), item)).collect();
    Node::VirtualList {
        key: TIMELINE,
        label_message: Message::ConversationTimelineLabel.key(),
        total_count: rows.len(),
        viewport_start: start,
        items,
    }
}

fn attachments_node(props: &ViewProps) -> Option<Node> {
    if props.attachments.is_empty() {
        return None;
    }
    let mut children = Vec::new();
    for (chip, keys) in props.attachments.iter().zip(CHIPS.iter()) {
        children.push(text_badge(keys.name, chip_tone(chip.status), &chip.name));
        children.extend(chip_status(keys.status, chip.status));
    }
    let hidden = props.attachments.len().saturating_sub(MAX_CHIPS);
    if hidden > 0 {
        children.push(Node::Text { key: MORE_ATTACHMENTS, text: format!("+{hidden}") });
    }
    Some(Node::Row { key: ATTACHMENTS, children })
}

fn button(command: Command, enabled: bool, key: &'static str) -> Node {
    Node::Button { key, message: command.label().key(), command: command.id_str(), enabled }
}

fn dock_node(props: &ViewProps) -> Node {
    let mut children = vec![button(Command::ConversationSend, props.can_send(), "conversation/send")];
    if matches!(props.execution, ExecutionView::Running | ExecutionView::Stopping) {
        let can_follow = props.can_send() && props.running();
        children.push(button(Command::ConversationSendQueue, can_follow, "conversation/send-queue"));
        children.push(button(Command::ConversationSendSteer, can_follow, "conversation/send-steer"));
        children.push(button(Command::ConversationStop, props.running(), "conversation/stop"));
    }
    if props.submission == SubmissionState::Reconciling {
        children.push(button(Command::ConversationReconcile, true, "conversation/reconcile"));
    }
    Node::Row { key: DOCK, children }
}

pub fn view(props: &ViewProps) -> Node {
    let mut children = vec![timeline_node(props)];
    match props.execution {
        ExecutionView::Running => {
            children
                .push(Node::Notice { key: "conversation/streaming", message: Message::ConversationStreaming.key() });
        }
        ExecutionView::Disconnected { pending_reconcile: true } => {
            children.push(Node::Notice { key: "conversation/syncing", message: Message::CommonLoading.key() });
        }
        ExecutionView::Idle | ExecutionView::Stopping | ExecutionView::Disconnected { pending_reconcile: false } => {}
    }
    if !props.queued.is_empty() {
        children.push(Node::ActionList {
            key: QUEUE,
            label_message: Message::ConversationQueued.key(),
            buttons: QUEUE_BUTTONS.to_vec(),
            entries: props.queued.iter().map(|queued| queued.text.clone()).collect(),
            enabled: true,
        });
    }
    if let Some(approval) = &props.approval {
        children.push(Node::ApprovalBanner {
            key: APPROVAL,
            title: approval.title.clone(),
            scope_detail: approval.scope_detail.clone(),
            risk: approval.risk,
            allow_once_cmd: Command::ApprovalAllowOnce.id_str(),
            allow_always_cmd: approval.allow_always.then_some(Command::ApprovalAllowAlways.id_str()),
            deny_cmd: Command::ApprovalDeny.id_str(),
        });
    }
    if props.submission == SubmissionState::Reconciling {
        children
            .push(Node::Notice { key: "conversation/reconciling", message: Message::ConversationReconciling.key() });
    }
    children.extend(attachments_node(props));
    children.push(Node::Textbox {
        key: COMPOSER,
        message: Message::ConversationComposerLabel.key(),
        value: props.draft.clone(),
        preedit: props.preedit.clone(),
    });
    children.push(dock_node(props));
    Node::Column { key: ROOT, children }
}

/// The page action a press asks for, judged against the props it was drawn from. A press the
/// page would not offer now (a disabled control, a gone row) asks for nothing.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Command(_) => match intent.command()? {
            Command::ConversationSend => props.can_send().then_some(FeatureAction::Send),
            Command::ConversationSendQueue => {
                (props.can_send() && props.running()).then_some(FeatureAction::SendWith(PromptDelivery::Queue))
            }
            Command::ConversationSendSteer => {
                (props.can_send() && props.running()).then_some(FeatureAction::SendWith(PromptDelivery::Steer))
            }
            Command::ConversationStop => props.running().then_some(FeatureAction::Stop),
            Command::ConversationReconcile => {
                (props.submission == SubmissionState::Reconciling).then_some(FeatureAction::ReconcileNow)
            }
            Command::ApprovalAllowOnce => {
                props.approval.as_ref().map(|_| FeatureAction::AnswerApproval(ApprovalAnswer::AllowOnce))
            }
            Command::ApprovalAllowAlways => props
                .approval
                .as_ref()
                .filter(|approval| approval.allow_always)
                .map(|_| FeatureAction::AnswerApproval(ApprovalAnswer::AllowAlways)),
            Command::ApprovalDeny => {
                props.approval.as_ref().map(|_| FeatureAction::AnswerApproval(ApprovalAnswer::Deny))
            }
            _ => None,
        },
        UiIntent::Choose { listbox, index } if listbox == QUEUE => {
            let queued = props.queued.get(index / QUEUE_BUTTONS.len())?;
            if index % QUEUE_BUTTONS.len() == 0 {
                (props.running() && queued.delivery == PromptDelivery::Queue)
                    .then(|| FeatureAction::SteerQueued(queued.id.clone()))
            } else {
                Some(FeatureAction::CancelQueued(queued.id.clone()))
            }
        }
        UiIntent::Choose { listbox, index: 0 } => {
            let rows = visible(props);
            let (start, mounted) = window(props, &rows);
            mounted.iter().enumerate().find_map(|(offset, (_, item))| match item {
                TimelineItemView::Artifact { preview, .. } if slot(start + offset).actions == listbox => {
                    Some(FeatureAction::OpenPreview(preview.clone()))
                }
                _ => None,
            })
        }
        UiIntent::Choose { .. } => None,
    }
}

#[cfg(test)]
mod tests;
