//! Conversation page: the session timeline, the non-modal approval bar, the queue dock and the
//! composer, as a pure view over the session projection.
//!
//! The timeline is a virtual list: only a window of [`VIEWPORT_ROWS`] rows is mounted, starting at
//! the scroll anchor. The page says which rows that are ([`viewport`]) and is given no others.
//! Mounted rows recycle a fixed set of slot keys (the row's position modulo the window size), so a
//! row keeps its keys while it stays in view. When the conversation is longer than the window, or the
//! window has left the newest rows, history controls move it ([`scroll_intent`],
//! [`ViewProps::scrolled`]). Approval requests show in a bar under the timeline that never traps
//! focus (#1478): the timeline, tabs and composer stay usable.
#![forbid(unsafe_code)]

mod comments;
mod elicitation;

use std::ops::Range;

use codepuppy_contracts::entities::{
    InboxItemId, MessageId, PartId, PreviewResourceRef, RiskClassification, SessionId,
};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::session::{CommentId, PromptDelivery};
use codepuppy_ui::components::{Markdown, markdown_block, markdown_link};
use codepuppy_ui::{ActionListButton, Choice, ChoiceLabel, Command, Message, Node, Tone, UiIntent, risk_tone};

pub use comments::{COMMENTS, CommentChipView};
pub use elicitation::{
    ELICITATION_CANCEL, ELICITATION_REFUSED, ELICITATION_SUBMIT, ELICITATION_TIMED_OUT, ElicitationControl,
    ElicitationFieldView, ElicitationStatus, ElicitationView, elicitation_field, elicitation_input,
    elicitation_options, elicitation_page,
};

/// Rows of the timeline mounted at once.
pub const VIEWPORT_ROWS: usize = 24;
/// Rows one press of the history controls moves the window by: half a window, so the rows at the edge
/// stay in view.
pub const SCROLL_STEP: usize = VIEWPORT_ROWS / 2;
/// Composer attachment chips shown one by one; more are counted.
pub const MAX_CHIPS: usize = 8;

const ROOT: &str = "conversation/root";
const TIMELINE: &str = "conversation/timeline";
/// The history controls; choice `index` is the [`TimelineScroll`] at that index of [`TimelineScroll::ALL`].
const HISTORY: &str = "conversation/history";
const QUEUE: &str = "conversation/queue";
const APPROVAL: &str = "conversation/approval";
const ATTACHMENTS: &str = "conversation/attachments";
const MORE_ATTACHMENTS: &str = "conversation/attachments-more";
/// Accessibility key of the composer; the shell routes typed text to it while focused.
pub const COMPOSER: &str = "conversation/composer";
/// Accessibility key of the attachment path field; the shell routes typed text to it while focused.
pub const ATTACHMENT_INPUT: &str = "conversation/attachment-input";
/// The button that attaches the file the path field names.
pub const ATTACH: &str = "conversation/attach";
/// The attached files, each with its remove button.
pub const ATTACHED_FILES: &str = "conversation/attached-files";
/// This page's own command, not one of the application's: attach the file the path field names.
pub const ATTACH_COMMAND: &str = "conversation.attachment.add";
/// The button that opens the file dialog of the system.
pub const CHOOSE_FILES: &str = "conversation/choose-files";
const CHOOSE_FILES_COMMAND: &str = "conversation.attachment.choose";
const ATTACH_ROW: &str = "conversation/attach-row";
/// The list the composer opened, and the line of it the keys are on.
pub const OFFERS: &str = "conversation/offers";
pub const OFFERS_MARKED: &str = "conversation/offers-marked";
pub const OFFERS_NONE: &str = "conversation/offers-none";
const DOCK: &str = "conversation/dock";
/// Says that the message waits, for the engine or for a command, and goes out by itself.
pub const HELD: &str = "conversation/held";
/// The button that ends the running answer, or takes a message back that still waits.
pub const STOP: &str = "conversation/stop";
/// Says that the last turn was cut off.
pub const CUT_OFF: &str = "conversation/cut-off";
/// Says that the engine did not come back, with the button that asks for the chat once more.
pub const OUT_OF_REACH: &str = "conversation/out-of-reach";
pub const READ_AGAIN: &str = "conversation/read-again";
const READ_AGAIN_COMMAND: &str = "conversation.read-again";
const REVERTED_BAR: &str = "conversation/reverted-bar";
/// Says that the chat goes on from before one of its messages.
pub const REVERTED: &str = "conversation/reverted";
/// How much of the chat the next message discards.
pub const REVERTED_DETAIL: &str = "conversation/reverted-detail";
/// The button that leaves the chat as it was before it was taken back.
pub const UNDO_EDIT: &str = "conversation/reverted-undo";
const UNDO_EDIT_COMMAND: &str = "conversation.reverted.undo";
const TIER_BAR: &str = "conversation/tier-bar";
/// The button next to the chat's tier; it opens and closes the selector.
pub const TIER_BUTTON: &str = "conversation/tier-button";
/// This page's own command: open or close the tier selector.
pub const TIER_COMMAND: &str = "conversation.tier.toggle";
/// The badge naming the tier the next message goes out in.
pub const TIER_BADGE: &str = "conversation/tier-current";
/// The open selector; choice `index` is the tier at that index of [`PermissionTier::ALL`].
pub const TIERS: &str = "conversation/tiers";
/// Says that this system has no sandbox, whatever the tier.
pub const NO_OS_SANDBOX: &str = "conversation/no-os-sandbox";

/// How full the context of the chat is, and the button that shows with what.
pub const CONTEXT_BUTTON: &str = "conversation/context";
const CONTEXT_COMMAND: &str = "conversation.context";
pub const CONTEXT_AMOUNT: &str = "conversation/context-amount";
const CONTEXT_DETAIL: &str = "conversation/context-detail";
/// What fills the context, and what was brought along.
pub const CONTEXT_GROUPS: &str = "conversation/context-groups";
pub const CONTEXT_SOURCES: &str = "conversation/context-sources";
/// The button that has the chat summed up.
pub const COMPACT: &str = "conversation/context-compact";
const COMPACT_COMMAND: &str = "conversation.context.compact";
/// The button that shows the figures of the chat.
pub const INFO_BUTTON: &str = "conversation/info";
const INFO_COMMAND: &str = "conversation.info";
const INFO_DETAIL: &str = "conversation/info-detail";
pub const INFO_FIGURES: &str = "conversation/info-figures";
pub const EXPORT_MARKDOWN: &str = "conversation/export-markdown";
const EXPORT_MARKDOWN_COMMAND: &str = "conversation.export.markdown";
pub const EXPORT_JSON: &str = "conversation/export-json";
const EXPORT_JSON_COMMAND: &str = "conversation.export.json";
/// Where the last export is now.
pub const EXPORTED: &str = "conversation/exported";
const RECORD_BAR: &str = "conversation/record-bar";
const EXPORT_BAR: &str = "conversation/export-bar";

const CHATS_BAR: &str = "conversation/sessions-bar";
/// The button that starts a new chat.
pub const NEW_CHAT: &str = "conversation/new";
const NEW_CHAT_COMMAND: &str = "conversation.new";
/// The button that opens and closes the list of past chats.
pub const CHATS_BUTTON: &str = "conversation/sessions-toggle";
const CHATS_COMMAND: &str = "conversation.sessions.toggle";
/// The search field of the open list; the shell routes typed text to it while focused.
pub const CHAT_SEARCH: &str = "conversation/sessions-search";
/// Says that the past chats of earlier are still on their way.
pub const CHATS_LOADING: &str = "conversation/chats-loading";
/// The past chats of the folder, each with a button that goes back to it.
pub const CHATS: &str = "conversation/sessions";

/// Submission state as projected by the session domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmissionState {
    Idle,
    /// The message waits for the engine, or for the models it offers, and goes out by itself. Until
    /// then it can be taken back like a running answer; the draft stays editable and may be sent too.
    Held,
    /// The message waits for the end of a command, and goes out by itself. It is taken back and followed like one
    /// that is held.
    Follows,
    Sending,
    /// The outcome is unknown: it is checked read-only and never resent automatically, so sending
    /// waits; the draft stays editable.
    Reconciling,
    /// The engine definitely refused the last send and nothing was sent. The page says so and the
    /// user may edit the draft or send it again.
    Refused,
}

/// Whether the session runs a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionView {
    Idle,
    /// The last turn was not done when its engine was gone. Nothing goes on with it by itself.
    CutOff,
    Running,
    /// A stop was requested and the turn has not ended yet.
    Stopping,
    /// The event stream is down; `pending_reconcile` while its history is read again without a press.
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
    /// The engine ended while it ran, and it may have done its work all the same.
    Unknown,
}

impl ToolStatusView {
    const fn message(self) -> Message {
        match self {
            Self::Running => Message::ConversationToolRunning,
            Self::Done => Message::ConversationToolDone,
            Self::Error => Message::ConversationToolError,
            Self::Unknown => Message::ConversationToolUnknown,
        }
    }

    const fn tone(self) -> Tone {
        match self {
            Self::Running => Tone::Info,
            Self::Done => Tone::Success,
            Self::Error => Tone::Danger,
            Self::Unknown => Tone::Warning,
        }
    }
}

/// One tool call card. `summary` is `None` for a metadata-only card (third party or unverified).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCardView {
    /// The part of the call the card shows.
    pub part: PartId,
    pub title: String,
    pub summary: Option<String>,
    pub provenance: ProvenanceView,
    pub risk: RiskClassification,
    pub status: ToolStatusView,
    /// Whether a card that folds shows its summary now; `None` for one that always does.
    pub expanded: Option<bool>,
}

impl ToolCardView {
    /// What the card says besides its title.
    fn details(&self) -> Option<&str> {
        self.summary.as_deref().filter(|summary| !summary.is_empty())
    }

    /// Whether the card is open, when there is something to fold.
    fn fold(&self) -> Option<bool> {
        self.expanded.filter(|_| self.details().is_some())
    }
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
        message: MessageId,
        text: String,
    },
    AssistantText {
        text: String,
        /// Whether the turn that runs still writes it.
        is_streaming: bool,
    },
    /// Among the rows only while reasoning summaries are shown.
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
    /// The row at this index of the conversation is the first in view.
    Pinned { item: usize },
}

/// The rows in view of a conversation of `total_rows` rows that is scrolled to `anchor`. The window stays full
/// whenever there are enough rows.
pub fn viewport(total_rows: usize, anchor: TimelineAnchor) -> Range<usize> {
    let last_full = total_rows.saturating_sub(VIEWPORT_ROWS);
    let start = match anchor {
        TimelineAnchor::FollowTail => last_full,
        TimelineAnchor::Pinned { item } => item.min(last_full),
    };
    start..start.saturating_add(VIEWPORT_ROWS).min(total_rows)
}

/// One follow-up waiting in the session queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedPromptView {
    pub id: InboxItemId,
    pub text: String,
    pub delivery: PromptDelivery,
}

/// The chat was taken back to one of its messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointView {
    /// How many messages of the user the next prompt discards, as far as it is known here.
    pub discards: Option<usize>,
    /// The words for that; `None` when there is nothing to say.
    pub detail: Option<String>,
}

/// The approval request shown in the non-modal bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineApprovalView {
    pub title: String,
    pub scope_detail: String,
    pub risk: RiskClassification,
    pub allow_always: bool,
}

/// One line of the list the composer opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferLineView {
    pub name: String,
    pub detail: String,
    /// Whether it can be picked.
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferGroupView {
    /// `None` for what a search left, in the order of how well it fits.
    pub title: Option<Message>,
    /// How to find more of them.
    pub hint: Option<Message>,
    pub lines: Vec<OfferLineView>,
}

/// The list the composer opened for a `/` or an `@`. Its lines count through all the groups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OffersView {
    pub groups: Vec<OfferGroupView>,
    /// The line the keys are on.
    pub marked: usize,
}

/// How full the context of the chat is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextView {
    /// `None` when it is not known how much its model takes.
    pub percent: Option<u64>,
    pub amount: String,
    /// What it is filled with; `None` while that is closed.
    pub detail: Option<ContextDetailView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextDetailView {
    /// What fills it, and what is left, each with its amount.
    pub groups: Vec<(String, String)>,
    /// What the chat was given besides what was said in it, each with its kind.
    pub sources: Vec<(String, String)>,
    /// Whether summing up the chat makes room.
    pub can_compact: bool,
}

/// The figures of the chat, and its export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatInfoView {
    /// `None` while they are read. The reason when they cannot be.
    pub figures: Option<Result<Vec<(String, String)>, Message>>,
    pub exporting: bool,
    /// Where the last export is, in words.
    pub exported: Option<String>,
}

/// A past chat to go back to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatView {
    pub session: SessionId,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub session: Option<SessionId>,
    /// How many rows the conversation has to show.
    pub total_rows: usize,
    pub anchor: TimelineAnchor,
    /// The rows in view: those of [`viewport`].
    pub timeline: Vec<TimelineItemView>,
    pub execution: ExecutionView,
    pub queued: Vec<QueuedPromptView>,
    /// Where the chat goes on from when that is not its end.
    pub checkpoint: Option<CheckpointView>,
    /// Whether the engine is being asked to take the chat back or forward again.
    pub moving: bool,
    pub approval: Option<InlineApprovalView>,
    pub draft: String,
    /// The input method's open composition, shown after the draft and not part of it.
    pub preedit: Option<String>,
    pub attachments: Vec<AttachmentChipView>,
    /// What goes along about lines of the changes.
    pub comments: Vec<CommentChipView>,
    /// The list over the composer; `None` while it is closed.
    pub offers: Option<OffersView>,
    /// `None` while it is not known.
    pub context: Option<ContextView>,
    /// `None` while they are closed.
    pub info: Option<ChatInfoView>,
    /// The path typed into the attachment field.
    pub attachment_input: String,
    pub submission: SubmissionState,
    /// The tier the next message goes out in; `None` for a chat whose tier is not known here.
    pub tier: Option<PermissionTier>,
    /// Whether the tier selector is open.
    pub choosing_tier: bool,
    /// Whether this system confines what the assistant runs.
    pub os_sandbox: bool,
    /// The past chats the search left, the one used last first; `None` while their list is closed.
    pub chats: Option<Vec<ChatView>>,
    /// Whether those of earlier are still on their way.
    pub chats_loading: bool,
    /// What was typed into the search field of the list.
    pub chat_query: String,
    /// The question that waits for the user, or waited too long.
    pub elicitation: Option<ElicitationView>,
}

impl ViewProps {
    /// An empty conversation with nothing pending.
    pub fn new(session: Option<SessionId>) -> Self {
        Self {
            session,
            total_rows: 0,
            anchor: TimelineAnchor::FollowTail,
            timeline: Vec::new(),
            execution: ExecutionView::Idle,
            queued: Vec::new(),
            checkpoint: None,
            moving: false,
            approval: None,
            draft: String::new(),
            preedit: None,
            attachments: Vec::new(),
            comments: Vec::new(),
            offers: None,
            context: None,
            info: None,
            attachment_input: String::new(),
            submission: SubmissionState::Idle,
            tier: Some(PermissionTier::default()),
            choosing_tier: false,
            os_sandbox: true,
            chats: None,
            chats_loading: false,
            chat_query: String::new(),
            elicitation: None,
        }
    }

    /// A definite refusal sent nothing, so the draft may be sent again; an unconfirmed send may not.
    fn can_send(&self) -> bool {
        let is_free = matches!(self.submission, SubmissionState::Idle | SubmissionState::Refused);
        (is_free || self.waits()) && (!self.draft.trim().is_empty() || !self.comments.is_empty())
    }

    /// Whether there is a running answer to end, or a message that waits to take back.
    fn can_stop(&self) -> bool {
        self.running() || self.waits()
    }

    /// Whether a message waits to be sent.
    const fn waits(&self) -> bool {
        matches!(self.submission, SubmissionState::Held | SubmissionState::Follows)
    }

    /// Whether the attachment field names a file.
    fn can_attach(&self) -> bool {
        !self.attachment_input.trim().is_empty()
    }

    /// Index of the first row in view among the rows of the conversation.
    pub fn viewport_start(&self) -> usize {
        viewport(self.total_rows, self.anchor).start
    }

    /// Whether the timeline keeps the newest rows in view as they arrive.
    pub const fn following_tail(&self) -> bool {
        matches!(self.anchor, TimelineAnchor::FollowTail)
    }

    /// The first row in view while the newest rows are.
    const fn last_full(&self) -> usize {
        self.total_rows.saturating_sub(VIEWPORT_ROWS)
    }

    /// The anchor after `scroll`. Moving newer onto the newest rows follows the tail again.
    pub fn scrolled(&self, scroll: TimelineScroll) -> TimelineAnchor {
        let start = self.viewport_start();
        let item = match scroll {
            TimelineScroll::Older => start.saturating_sub(SCROLL_STEP),
            TimelineScroll::Newer => start.saturating_add(SCROLL_STEP),
            TimelineScroll::Latest => return TimelineAnchor::FollowTail,
        };
        if item < self.last_full() { TimelineAnchor::Pinned { item } } else { TimelineAnchor::FollowTail }
    }

    /// Whether `scroll` would move the window now.
    fn can_scroll(&self, scroll: TimelineScroll) -> bool {
        match scroll {
            TimelineScroll::Older => self.viewport_start() > 0,
            TimelineScroll::Newer => self.viewport_start() < self.last_full(),
            TimelineScroll::Latest => !self.following_tail(),
        }
    }

    /// Whether the history controls are shown: there is more than one window of rows, or the window
    /// has left the tail.
    const fn shows_history(&self) -> bool {
        self.total_rows > VIEWPORT_ROWS || !self.following_tail()
    }

    const fn running(&self) -> bool {
        matches!(self.execution, ExecutionView::Running)
    }
}

/// A move of the timeline window the history controls ask for. The window is the host's to keep:
/// it stores [`ViewProps::scrolled`] as the next [`ViewProps::anchor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimelineScroll {
    /// Half a window towards the first message.
    Older,
    /// Half a window towards the newest message.
    Newer,
    /// Back to the newest message, following new ones again.
    Latest,
}

impl TimelineScroll {
    /// In the order the history controls show them.
    pub const ALL: [TimelineScroll; 3] = [Self::Older, Self::Newer, Self::Latest];

    const fn choice_key(self) -> &'static str {
        match self {
            Self::Older => "conversation/history-older",
            Self::Newer => "conversation/history-newer",
            Self::Latest => "conversation/history-latest",
        }
    }

    const fn message(self) -> Message {
        match self {
            Self::Older => Message::ConversationHistoryOlder,
            Self::Newer => Message::ConversationHistoryNewer,
            Self::Latest => Message::ConversationHistoryLatest,
        }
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
    /// End the running answer, or take back the message that still waits.
    Stop,
    /// Check read-only whether the last send was accepted.
    ReconcileNow,
    /// Ask for the history of the chat once more.
    ReadAgain,
    SteerQueued(InboxItemId),
    /// Withdraw a queued follow-up before it is delivered.
    CancelQueued(InboxItemId),
    /// Take the chat back to before this message and put its text into the composer.
    EditMessage(MessageId),
    /// Leave the chat as it was before it was taken back.
    UndoEdit,
    OpenPreview(PreviewResourceRef),
    /// Open a block of an answer by itself in the preview: its text, and the words after its fence.
    OpenBlock {
        info: String,
        source: String,
    },
    /// Open what a link of an answer names.
    OpenLink(String),
    AnswerApproval(ApprovalAnswer),
    /// Attach the file the path field names.
    Attach,
    /// Ask the system for files to attach.
    ChooseFiles,
    /// Pick this line of [`ViewProps::offers`].
    PickOffer(usize),
    /// Show what fills the context, or close that again.
    ToggleContext,
    /// Sum up the chat to make room.
    Compact,
    /// Show the figures of the chat, or close them again.
    ToggleInfo,
    ExportMarkdown,
    ExportJson,
    /// Take the attachment at this index of [`ViewProps::attachments`] off the draft.
    RemoveAttachment(usize),
    /// Go to the line this one of [`ViewProps::comments`] is about.
    ShowComment(CommentId),
    RemoveComment(CommentId),
    /// Open the tier selector, or close it again.
    ToggleTiers,
    /// Send the next messages of this chat in this tier.
    SelectTier(PermissionTier),
    /// Open or fold the card of this tool call.
    ToggleToolCard(PartId),
    /// Go to a chat nothing was said in yet.
    NewChat,
    /// Open the list of past chats, or close it again.
    ToggleChats,
    /// Go back to a past chat.
    OpenChat(SessionId),
    /// Press the option of a field of the question, each by its index.
    PickElicitation {
        field: usize,
        option: usize,
    },
    /// Open the page the field of the question points to, by its index.
    OpenElicitationPage {
        field: usize,
    },
    /// Send what was filled in as the answer of the question.
    SubmitElicitation,
    /// Take the question back unanswered.
    CancelElicitation,
}

/// The keys one mounted timeline row uses.
struct SlotKeys {
    row: &'static str,
    header: &'static str,
    provenance: &'static str,
    risk: &'static str,
    status: &'static str,
    body: &'static str,
    /// The buttons that open a figure of the answer by itself.
    figures: &'static str,
    detail: &'static str,
    actions: &'static str,
    /// The button that edits the message, and the command only it has.
    edit: &'static str,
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
            figures: concat!("conversation/item-", $slot, ":figures"),
            detail: concat!("conversation/item-", $slot, ":detail"),
            actions: concat!("conversation/item-", $slot, ":actions"),
            edit: concat!("conversation/item-", $slot, ":edit"),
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

const REMOVE_BUTTON: ActionListButton =
    ActionListButton { part: "remove", message: Message::ConversationRemoveAttachment.key() };

const OPEN_CHAT_BUTTON: ActionListButton = ActionListButton { part: "open", message: Message::WorkspaceDiffOpen.key() };

/// The button of a tool card that folds, by whether it is open now.
const fn fold_button(open: bool) -> ActionListButton {
    let message = if open { Message::ApprovalDismiss } else { Message::WorkspaceDiffOpen };
    ActionListButton { part: "fold", message: message.key() }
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

fn row_node(keys: &'static SlotKeys, item: &TimelineItemView, moving: bool) -> Node {
    let text = |content: &str| Node::Text { key: keys.body, text: content.to_owned() };
    let children = match item {
        TimelineItemView::AssistantText { text: content, is_streaming } => {
            vec![Markdown::new(keys.body, content).streaming(*is_streaming).opens(keys.figures).into()]
        }
        TimelineItemView::UserText { text: content, .. } => vec![
            text(content),
            Node::Button {
                key: keys.edit,
                message: Message::ConversationEditResend.key(),
                command: keys.edit,
                enabled: !moving,
            },
        ],
        TimelineItemView::Reasoning { summary: content } | TimelineItemView::CompactionSummary { summary: content } => {
            vec![text(content)]
        }
        TimelineItemView::ToolCard(card) => {
            let mut badges = vec![
                message_badge(keys.provenance, card.provenance.tone(), card.provenance.message()),
                message_badge(keys.risk, risk_tone(card.risk), Message::risk(card.risk)),
                message_badge(keys.status, card.status.tone(), card.status.message()),
            ];
            let mut rest = Vec::new();
            match card.fold() {
                Some(open) => rest.push(Node::ActionList {
                    key: keys.actions,
                    label_message: fold_button(open).message,
                    buttons: vec![fold_button(open)],
                    entries: vec![card.title.clone()],
                    enabled: true,
                }),
                None => badges.push(text(&card.title)),
            }
            if let Some(details) = card.details().filter(|_| card.fold() != Some(false)) {
                rest.push(Node::Text { key: keys.detail, text: details.to_owned() });
            }
            rest.insert(0, Node::Row { key: keys.header, children: badges });
            rest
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
    let start = props.viewport_start();
    let rows = props.timeline.iter().enumerate();
    let items = rows.map(|(offset, item)| row_node(slot(start + offset), item, props.moving)).collect();
    Node::VirtualList {
        key: TIMELINE,
        label_message: Message::ConversationTimelineLabel.key(),
        total_count: props.total_rows,
        viewport_start: start,
        items,
    }
}

fn history_node(props: &ViewProps) -> Option<Node> {
    props.shows_history().then(|| Node::Listbox {
        key: HISTORY,
        message: Message::ConversationHistoryLabel.key(),
        choices: TimelineScroll::ALL
            .iter()
            .map(|scroll| {
                Choice::message(scroll.choice_key(), scroll.message().key(), false, props.can_scroll(*scroll))
            })
            .collect(),
    })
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

/// The keys of one group of the open list.
struct OfferKeys {
    group: &'static str,
    hint: &'static str,
    lines: &'static str,
}

macro_rules! offer_keys {
    ($($group:literal)+) => {
        [$(OfferKeys {
            group: concat!("conversation/offers-", $group),
            hint: concat!("conversation/offers-", $group, ":hint"),
            lines: concat!("conversation/offers-", $group, ":lines"),
        },)+]
    };
}

/// A list has five groups at most.
const OFFER_GROUPS: [OfferKeys; 5] = offer_keys!("0" "1" "2" "3" "4");
const PICK_BUTTON: ActionListButton = ActionListButton { part: "pick", message: Message::ComposerPick.key() };

/// The key of the lines of the group at `index` of the open list.
pub fn offer_lines(index: usize) -> Option<&'static str> {
    OFFER_GROUPS.get(index).map(|keys| keys.lines)
}

fn offers_node(offers: &OffersView) -> Node {
    let line = |line: &OfferLineView| match line.detail.as_str() {
        "" => line.name.clone(),
        detail => format!("{}  {detail}", line.name),
    };
    let mut children = Vec::new();
    for (group, keys) in offers.groups.iter().zip(&OFFER_GROUPS) {
        let mut listed = Vec::new();
        listed.extend(group.hint.map(|hint| Node::Notice { key: keys.hint, message: hint.key() }));
        if !group.lines.is_empty() {
            listed.push(Node::ActionList {
                key: keys.lines,
                label_message: group.title.unwrap_or(Message::ComposerOffers).key(),
                buttons: vec![PICK_BUTTON],
                entries: group.lines.iter().map(line).collect(),
                enabled: true,
            });
        }
        children.push(match group.title {
            Some(title) => Node::Section { key: keys.group, title_message: title.key(), children: listed },
            None => Node::Column { key: keys.group, children: listed },
        });
    }
    let marked = offers.groups.iter().flat_map(|group| &group.lines).nth(offers.marked);
    children.push(match marked {
        Some(marked) => Node::Text { key: OFFERS_MARKED, text: format!("↵ {}", marked.name) },
        None => Node::Notice { key: OFFERS_NONE, message: Message::ComposerNoMatches.key() },
    });
    Node::Column { key: OFFERS, children }
}

/// The attached files by name, each with its remove button.
fn attached_files_node(props: &ViewProps) -> Option<Node> {
    (!props.attachments.is_empty()).then(|| Node::ActionList {
        key: ATTACHED_FILES,
        label_message: Message::ConversationRemoveAttachment.key(),
        buttons: vec![REMOVE_BUTTON],
        entries: props.attachments.iter().map(|chip| chip.name.clone()).collect(),
        enabled: true,
    })
}

fn attach_node(props: &ViewProps) -> Node {
    let field = Node::TextInput {
        key: ATTACHMENT_INPUT,
        label_message: Message::ConversationAttach.key(),
        value: props.attachment_input.clone(),
        placeholder_message: Message::ConversationAttach.key(),
        editable: true,
    };
    let attach = Node::Button {
        key: ATTACH,
        message: Message::ConversationAttach.key(),
        command: ATTACH_COMMAND,
        enabled: props.can_attach(),
    };
    let choose = Node::Button {
        key: CHOOSE_FILES,
        message: Message::ComposerChooseFiles.key(),
        command: CHOOSE_FILES_COMMAND,
        enabled: true,
    };
    Node::Row { key: ATTACH_ROW, children: vec![field, attach, choose] }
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
    }
    if props.can_stop() || props.execution == ExecutionView::Stopping {
        children.push(button(Command::ConversationStop, props.can_stop(), STOP));
    }
    if props.submission == SubmissionState::Reconciling {
        children.push(button(Command::ConversationReconcile, true, "conversation/reconcile"));
    }
    Node::Row { key: DOCK, children }
}

/// Says that the chat was taken back, what the next prompt does to the rest, and the way back to its end.
fn checkpoint_node(props: &ViewProps) -> Option<Node> {
    let checkpoint = props.checkpoint.as_ref()?;
    let mut children = vec![Node::Notice { key: REVERTED, message: Message::ConversationReverted.key() }];
    children.extend(checkpoint.detail.iter().map(|detail| Node::Text { key: REVERTED_DETAIL, text: detail.clone() }));
    children.push(Node::Button {
        key: UNDO_EDIT,
        message: Message::ConversationRevertedUndo.key(),
        command: UNDO_EDIT_COMMAND,
        enabled: !props.moving,
    });
    Some(Node::Row { key: REVERTED_BAR, children })
}

/// The keys of one tier in the open selector.
struct TierKeys {
    choice: &'static str,
    row: &'static str,
    name: &'static str,
    hint: &'static str,
}

macro_rules! tier_keys {
    ($($tier:literal)+) => {
        [$(TierKeys {
            choice: concat!("conversation/tier-", $tier),
            row: concat!("conversation/tier-", $tier, ":row"),
            name: concat!("conversation/tier-", $tier, ":name"),
            hint: concat!("conversation/tier-", $tier, ":hint"),
        },)+]
    };
}

/// In the order of [`PermissionTier::ALL`].
const TIER_KEYS: [TierKeys; PermissionTier::ALL.len()] = tier_keys!("read-only" "ask" "auto" "unsandboxed");

const fn tier_tone(tier: PermissionTier) -> Tone {
    match tier {
        PermissionTier::ReadOnly | PermissionTier::Ask | PermissionTier::Auto => Tone::Neutral,
        PermissionTier::FullUnsandboxed => Tone::Danger,
    }
}

/// The chat's tier next to the composer and, while the selector is open, every tier with what it does.
fn tier_nodes(props: &ViewProps) -> Vec<Node> {
    let mut bar = vec![Node::Button {
        key: TIER_BUTTON,
        message: Message::PermissionTierLabel.key(),
        command: TIER_COMMAND,
        enabled: true,
    }];
    bar.extend(props.tier.map(|tier| message_badge(TIER_BADGE, tier_tone(tier), Message::permission_tier(tier))));
    let mut nodes = vec![Node::Row { key: TIER_BAR, children: bar }];
    if props.choosing_tier {
        let tiers = || PermissionTier::ALL.into_iter().zip(&TIER_KEYS);
        nodes.push(Node::Listbox {
            key: TIERS,
            message: Message::PermissionTierLabel.key(),
            choices: tiers()
                .map(|(tier, keys)| {
                    let name = Message::permission_tier(tier).key();
                    Choice::message(keys.choice, name, props.tier == Some(tier), true)
                })
                .collect(),
        });
        nodes.extend(tiers().map(|(tier, keys)| Node::Row {
            key: keys.row,
            children: vec![
                message_badge(keys.name, tier_tone(tier), Message::permission_tier(tier)),
                Node::Notice { key: keys.hint, message: Message::permission_tier_hint(tier).key() },
            ],
        }));
    }
    if !props.os_sandbox {
        nodes.push(Node::Notice { key: NO_OS_SANDBOX, message: Message::PermissionNoOsSandbox.key() });
    }
    nodes
}

/// The way to a new chat and, while it is open, the list of the past ones with its search.
fn chats_nodes(props: &ViewProps) -> Vec<Node> {
    let new = Node::Button {
        key: NEW_CHAT,
        message: Message::ConversationNew.key(),
        command: NEW_CHAT_COMMAND,
        enabled: props.session.is_some(),
    };
    let past = Node::Button {
        key: CHATS_BUTTON,
        message: Message::ConversationSessionsLabel.key(),
        command: CHATS_COMMAND,
        enabled: true,
    };
    let mut nodes = vec![Node::Row { key: CHATS_BAR, children: vec![new, past] }];
    if let Some(chats) = &props.chats {
        nodes.push(Node::TextInput {
            key: CHAT_SEARCH,
            label_message: Message::ConversationSessionsSearch.key(),
            value: props.chat_query.clone(),
            placeholder_message: Message::ConversationSessionsSearch.key(),
            editable: true,
        });
        nodes.push(Node::ActionList {
            key: CHATS,
            label_message: Message::ConversationSessionsLabel.key(),
            buttons: vec![OPEN_CHAT_BUTTON],
            entries: chats.iter().map(|chat| chat.title.clone()).collect(),
            enabled: true,
        });
        if props.chats_loading {
            nodes.push(Node::Notice { key: CHATS_LOADING, message: Message::CommonLoading.key() });
        }
    }
    nodes
}

/// Whether the open figures offer an export now.
fn can_export(props: &ViewProps) -> bool {
    props.info.as_ref().is_some_and(|info| !info.exporting)
}

/// Each name with what belongs to it, one to a line.
fn lines(key: &'static str, of: &[(String, String)]) -> Node {
    let lines: Vec<String> = of.iter().map(|(name, detail)| format!("{name}  {detail}")).collect();
    Node::Text { key, text: lines.join("\n") }
}

/// How full the chat is and what it is as a whole, each with what is open of it.
fn record_nodes(props: &ViewProps) -> Vec<Node> {
    let own = |key, message: Message, command, enabled| Node::Button { key, message: message.key(), command, enabled };
    let mut bar = Vec::new();
    if let Some(context) = &props.context {
        let percent = context.percent.map(|percent| format!("{percent}%  ")).unwrap_or_default();
        bar.push(own(CONTEXT_BUTTON, Message::ContextUsed, CONTEXT_COMMAND, true));
        bar.push(Node::Text { key: CONTEXT_AMOUNT, text: format!("{percent}{}", context.amount) });
    }
    if props.session.is_some() {
        bar.push(own(INFO_BUTTON, Message::ChatInfo, INFO_COMMAND, true));
    }
    if bar.is_empty() {
        return Vec::new();
    }
    let mut nodes = vec![Node::Row { key: RECORD_BAR, children: bar }];
    if let Some(detail) = props.context.as_ref().and_then(|context| context.detail.as_ref()) {
        let mut children = vec![lines(CONTEXT_GROUPS, &detail.groups)];
        if !detail.sources.is_empty() {
            children.push(lines(CONTEXT_SOURCES, &detail.sources));
        }
        children.push(own(COMPACT, Message::ContextCompact, COMPACT_COMMAND, detail.can_compact));
        nodes.push(Node::Section { key: CONTEXT_DETAIL, title_message: Message::ContextFilling.key(), children });
    }
    if let Some(info) = &props.info {
        let mut children = vec![match &info.figures {
            None => Node::Notice { key: INFO_FIGURES, message: Message::CommonLoading.key() },
            Some(Ok(figures)) => lines(INFO_FIGURES, figures),
            Some(Err(why)) => Node::Notice { key: INFO_FIGURES, message: why.key() },
        }];
        let exports = vec![
            own(EXPORT_MARKDOWN, Message::ChatExportMarkdown, EXPORT_MARKDOWN_COMMAND, !info.exporting),
            own(EXPORT_JSON, Message::ChatExportJson, EXPORT_JSON_COMMAND, !info.exporting),
        ];
        children.push(Node::Row { key: EXPORT_BAR, children: exports });
        children.extend(info.exported.iter().map(|to| Node::Text { key: EXPORTED, text: to.clone() }));
        nodes.push(Node::Section { key: INFO_DETAIL, title_message: Message::ChatInfo.key(), children });
    }
    nodes
}

pub fn view(props: &ViewProps) -> Node {
    let mut children = chats_nodes(props);
    children.push(timeline_node(props));
    children.extend(history_node(props));
    match props.execution {
        ExecutionView::Running => {
            children
                .push(Node::Notice { key: "conversation/streaming", message: Message::ConversationStreaming.key() });
        }
        ExecutionView::Disconnected { pending_reconcile: true } => {
            children.push(Node::Notice { key: "conversation/syncing", message: Message::CommonLoading.key() });
        }
        ExecutionView::Disconnected { pending_reconcile: false } => {
            children.push(Node::Alert { key: OUT_OF_REACH, message: Message::ConversationOutOfReach.key() });
            children.push(Node::Button {
                key: READ_AGAIN,
                message: Message::ShellRetry.key(),
                command: READ_AGAIN_COMMAND,
                enabled: true,
            });
        }
        ExecutionView::CutOff => {
            children.push(Node::Notice { key: CUT_OFF, message: Message::ConversationCutOff.key() });
        }
        ExecutionView::Idle | ExecutionView::Stopping => {}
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
    children.extend(checkpoint_node(props));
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
    children.extend(props.elicitation.as_ref().map(elicitation::node));
    match props.submission {
        SubmissionState::Reconciling => children
            .push(Node::Notice { key: "conversation/reconciling", message: Message::ConversationReconciling.key() }),
        SubmissionState::Refused => {
            children.push(Node::Alert { key: "conversation/rejected", message: Message::ConversationRejected.key() });
        }
        SubmissionState::Held => {
            children.push(Node::Notice { key: HELD, message: Message::ConversationHeld.key() });
        }
        SubmissionState::Follows => {
            children.push(Node::Notice { key: HELD, message: Message::ConversationFollows.key() });
        }
        SubmissionState::Idle | SubmissionState::Sending => {}
    }
    children.extend(attachments_node(props));
    children.extend(attached_files_node(props));
    children.extend(comments::node(&props.comments));
    children.push(attach_node(props));
    children.extend(props.offers.as_ref().map(offers_node));
    children.push(Node::Textbox {
        key: COMPOSER,
        message: Message::ConversationComposerLabel.key(),
        value: props.draft.clone(),
        preedit: props.preedit.clone(),
    });
    children.extend(tier_nodes(props));
    children.extend(record_nodes(props));
    children.push(dock_node(props));
    Node::Column { key: ROOT, children }
}

/// The row in view whose keys `are` the ones looked for.
fn mounted(props: &ViewProps, are: impl Fn(&SlotKeys) -> bool) -> Option<&TimelineItemView> {
    let start = props.viewport_start();
    props.timeline.iter().enumerate().find(|(offset, _)| are(slot(start + offset))).map(|(_, item)| item)
}

/// The page action a press asks for, judged against the props it was drawn from. A press the
/// page would not offer now (a disabled control, a gone row) asks for nothing.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    if let Some(action) = props.elicitation.as_ref().and_then(|asked| elicitation::intent_action(asked, intent)) {
        return Some(action);
    }
    match intent {
        UiIntent::Command(ATTACH_COMMAND) => props.can_attach().then_some(FeatureAction::Attach),
        UiIntent::Command(CHOOSE_FILES_COMMAND) => Some(FeatureAction::ChooseFiles),
        UiIntent::Command(CONTEXT_COMMAND) => props.context.as_ref().map(|_| FeatureAction::ToggleContext),
        UiIntent::Command(COMPACT_COMMAND) => {
            let detail = props.context.as_ref()?.detail.as_ref()?;
            detail.can_compact.then_some(FeatureAction::Compact)
        }
        UiIntent::Command(READ_AGAIN_COMMAND) => Some(FeatureAction::ReadAgain),
        UiIntent::Command(INFO_COMMAND) => props.session.as_ref().map(|_| FeatureAction::ToggleInfo),
        UiIntent::Command(EXPORT_MARKDOWN_COMMAND) => can_export(props).then_some(FeatureAction::ExportMarkdown),
        UiIntent::Command(EXPORT_JSON_COMMAND) => can_export(props).then_some(FeatureAction::ExportJson),
        UiIntent::Command(TIER_COMMAND) => Some(FeatureAction::ToggleTiers),
        UiIntent::Command(NEW_CHAT_COMMAND) => props.session.as_ref().map(|_| FeatureAction::NewChat),
        UiIntent::Command(CHATS_COMMAND) => Some(FeatureAction::ToggleChats),
        UiIntent::Command(UNDO_EDIT_COMMAND) => {
            (props.checkpoint.is_some() && !props.moving).then_some(FeatureAction::UndoEdit)
        }
        UiIntent::Command(command) if SLOTS.iter().any(|keys| keys.edit == command) => {
            match mounted(props, |keys| keys.edit == command)? {
                TimelineItemView::UserText { message, .. } if !props.moving => {
                    Some(FeatureAction::EditMessage(message.clone()))
                }
                _ => None,
            }
        }
        UiIntent::Command(_) => match intent.command()? {
            Command::ConversationSend => props.can_send().then_some(FeatureAction::Send),
            Command::ConversationSendQueue => {
                (props.can_send() && props.running()).then_some(FeatureAction::SendWith(PromptDelivery::Queue))
            }
            Command::ConversationSendSteer => {
                (props.can_send() && props.running()).then_some(FeatureAction::SendWith(PromptDelivery::Steer))
            }
            Command::ConversationStop => props.can_stop().then_some(FeatureAction::Stop),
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
        UiIntent::Choose { listbox, index } if OFFER_GROUPS.iter().any(|keys| keys.lines == listbox) => {
            let groups = &props.offers.as_ref()?.groups;
            let at = OFFER_GROUPS.iter().position(|keys| keys.lines == listbox)?;
            groups.get(at)?.lines.get(index).filter(|line| line.enabled)?;
            let before: usize = groups.iter().take(at).map(|group| group.lines.len()).sum();
            Some(FeatureAction::PickOffer(before + index))
        }
        UiIntent::Choose { listbox: ATTACHED_FILES, index } => {
            (index < props.attachments.len()).then_some(FeatureAction::RemoveAttachment(index))
        }
        UiIntent::Choose { listbox: COMMENTS, .. } => comments::intent_action(&props.comments, intent),
        UiIntent::Choose { listbox: TIERS, index } => {
            let tier = PermissionTier::ALL.get(index).copied();
            tier.filter(|_| props.choosing_tier).map(FeatureAction::SelectTier)
        }
        UiIntent::Choose { listbox: CHATS, index } => {
            props.chats.as_ref()?.get(index).map(|chat| FeatureAction::OpenChat(chat.session.clone()))
        }
        // History controls move the window, which is not a page action (see `scroll_intent`).
        UiIntent::Choose { listbox, .. } if listbox == HISTORY => None,
        UiIntent::Choose { listbox, index } if SLOTS.iter().any(|keys| keys.figures == listbox) => {
            let TimelineItemView::AssistantText { text, .. } = mounted(props, |keys| keys.figures == listbox)? else {
                return None;
            };
            markdown_block(text, index).map(|(info, source)| FeatureAction::OpenBlock { info, source })
        }
        UiIntent::Choose { listbox, index } => {
            match mounted(props, |keys| [keys.body, keys.actions].contains(&listbox))? {
                TimelineItemView::AssistantText { text, .. } => markdown_link(text, index).map(FeatureAction::OpenLink),
                TimelineItemView::Artifact { preview, .. } if index == 0 => {
                    Some(FeatureAction::OpenPreview(preview.clone()))
                }
                TimelineItemView::ToolCard(card) if index == 0 => {
                    card.fold().map(|_| FeatureAction::ToggleToolCard(card.part.clone()))
                }
                _ => None,
            }
        }
        UiIntent::Placed { .. } | UiIntent::Terminal { .. } | UiIntent::Diff { .. } => None,
    }
}

/// The window move a press on the history controls asks for, judged against the props it was drawn
/// from: a control the page does not show or has disabled asks for nothing.
pub fn scroll_intent(props: &ViewProps, intent: UiIntent) -> Option<TimelineScroll> {
    match intent {
        UiIntent::Choose { listbox, index } if listbox == HISTORY && props.shows_history() => {
            TimelineScroll::ALL.get(index).copied().filter(|scroll| props.can_scroll(*scroll))
        }
        UiIntent::Choose { .. }
        | UiIntent::Command(_)
        | UiIntent::Placed { .. }
        | UiIntent::Terminal { .. }
        | UiIntent::Diff { .. } => None,
    }
}

#[cfg(test)]
mod tests;
