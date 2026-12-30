//! The page of a chat, and the first one that only greets, as a pure view over the session projection: what was
//! said and done, what waits for the user, and the composer.
//!
//! Of a long chat the page has the turns around the place its window is at ([`ViewProps::first_row`]), and asks
//! for others while the user scrolls ([`scroll_intent`], [`ViewProps::scrolled`]). What waits for the user stands
//! over the composer and never traps focus (#1478): the chat, the tabs and the composer stay usable.
#![forbid(unsafe_code)]

mod attachments;
mod comments;
mod composer;
mod elicitation;
mod ending;
mod failure;
mod files;
mod given;
mod helpers;
mod installs;
mod models;
mod pictures;
mod record;
mod steps;
mod turns;

use std::collections::BTreeMap;
use std::ops::Range;

use codepuppy_contracts::entities::{
    CanonicalDirectory, InboxItemId, InstallScope, MessageId, PackageId, PartId, PreviewResourceRef,
    RiskClassification, SessionId,
};
use codepuppy_contracts::models::{ModelKey, ProviderId, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::session::{
    CommentId, Excerpt, FailureCause, PlannedTask, PromptDelivery, SentComment, StepResult,
};
use codepuppy_ui::components::{
    ApprovalDockCard, ApprovalProvenance, ApprovalTarget, Banner, Button, ChatNotice, ChatPage, DockLine, OfferIcon,
    OfferLook, Picture, PictureRoute, QuestionCall, TaskList, Text, markdown_block, markdown_link, markdown_pictures,
};
use codepuppy_ui::theme::Tone;
use codepuppy_ui::{ChoiceLabel, Command, DrawnFor, I18nCatalog, IconName, Locale, Message, Node, UiIntent, nodes};

pub use attachments::{AttachmentChipView, ChipStatus, FileNote, LARGE_PICTURE, LargePictureView, PictureView};
pub use comments::{COMMENTS, CommentChipView};
pub use elicitation::{
    ELICITATION_CANCEL, ELICITATION_REFUSED, ELICITATION_SOURCE, ELICITATION_SUBMIT, ELICITATION_TIMED_OUT,
    ElicitationControl, ElicitationFieldView, ElicitationOptionView, ElicitationStatus, ElicitationView,
    elicitation_field, elicitation_input, elicitation_options, elicitation_page,
};
pub use given::{GivenFileView, GivenPlace};
pub use helpers::{HelperView, ParentView, TO_PARENT, helper_key};
pub use installs::{InstallHelp, InstallView};
pub use models::{
    EFFORT, EFFORTS, MODEL_BUTTON, MODEL_SEARCH, MODELS, ModelListView, ModelRowView, ModelView, ModelsView,
    ProviderView, PurseView,
};
pub use pictures::{MadePictureView, PicturePress, PictureStanding};
pub use record::tools;
pub use turns::{item_key, turn_key};

/// How many rows of a long chat the page has at least. The turns at both ends of them are whole.
pub const VIEWPORT_ROWS: usize = 64;
/// How many of them stand before the row the window is at.
const ROWS_BEFORE: usize = 24;

const ROOT: &str = "conversation/root";
/// What the first page greets with.
pub const GREETING: &str = "conversation/root:greeting";
/// Says on the first page that the configuration of the user has no effect.
pub const CONFIGURATION: &str = "home/configuration";
const CONFIGURATION_COMMAND: &str = "home.configuration.open";
/// A page tells with it which turn is the first in view.
const TURNS: &str = "conversation/turns";
const LATEST_COMMAND: &str = "conversation.latest";
/// What a press in a chat is about. Its index is the [`mark`] of the part, with a number behind it.
const EDIT: &str = "conversation/edit";
const STEPS: &str = "conversation/steps";
/// The views of connectors a step opens, and the tasks it has: each with its number there.
const VIEWS: &str = "conversation/views";
const CONNECTOR_TASKS: &str = "conversation/connector-tasks";
const LINKS: &str = "conversation/links";
/// The blocks of an answer that open by themselves, those whose numbers are kept as a file, and its pictures.
const FIGURES: &str = "conversation/figures";
const TABLES: &str = "conversation/tables";
const PICTURES: &str = "conversation/pictures";
/// The times in the texts, which a recording plays from.
const TIMES: &str = "conversation/times";
const FILES: &str = "conversation/files";
/// The files a step gave, each with its number there.
const GIVEN: &str = "conversation/given";
/// What a step made or began.
const OPENS: &str = "conversation/opens";
/// The buttons on the card of an extension.
const INSTALLS: &str = "conversation/installs";
/// The buttons that sign in to the connector a step could not use.
const SIGN_INS: &str = "conversation/sign-ins";
/// The messages that wait for the running answer.
pub const QUEUE: &str = "conversation/queue";
/// The card of the approval that waits.
pub const APPROVAL: &str = "conversation/approval";
/// Accessibility key of the composer; the shell routes typed text to it while focused.
pub const COMPOSER: &str = "conversation/composer";
/// The button that sends the message.
pub const SEND: &str = "conversation/send";
/// Accessibility key of the attachment path field; the shell routes typed text to it while focused.
pub const ATTACHMENT_INPUT: &str = "conversation/attachment-input";
/// The attached files, each with its remove button.
pub const ATTACHED_FILES: &str = "conversation/attached-files";
/// The plus of the composer, and what it offers.
pub const ADD: &str = "conversation/add";
pub const ADD_ROWS: &str = "conversation/add-rows";
const CHOOSE_FILES_COMMAND: &str = "conversation.attachment.choose";
/// The list the composer opened for a `/` or an `@`.
pub const OFFERS: &str = "conversation/offers";
/// Says that the message waits, for the engine or for a command, and goes out by itself.
pub const HELD: &str = "conversation/held";
/// Signs in, for the last message waits for that.
pub const HELD_SIGN_IN: &str = "conversation/held-sign-in";
/// Says that it is not known whether the last message arrived.
pub const RECONCILING: &str = "conversation/reconciling";
/// Says that the engine did not take the last message.
pub const REJECTED: &str = "conversation/rejected";
/// The button that ends the running answer, or takes a message back that still waits.
pub const STOP: &str = "conversation/stop";
/// Says that the last turn was cut off.
pub const CUT_OFF: &str = "conversation/cut-off";
/// The tasks the assistant plans to do.
pub const TASKS: &str = "conversation/tasks";
/// The last turn is to go on, and the composer is to be written in.
const GO_ON_COMMAND: &str = "conversation.turn.go-on";
const WRITE_COMMAND: &str = "conversation.turn.write";
/// Says that the engine did not come back, with [`READ_AGAIN`] beside it.
pub const OUT_OF_REACH: &str = "conversation/out-of-reach";
/// Says that the chat goes on from before one of its messages.
pub const REVERTED: &str = "conversation/reverted";
/// How much of the chat the next message discards.
pub const REVERTED_DETAIL: &str = "conversation/reverted-detail";
/// Says that the chat goes back to one of its messages once its turn ends.
pub const GOES_BACK: &str = "conversation/goes-back";
/// The button that leaves the chat as it was before it was taken back.
pub const UNDO_EDIT: &str = "conversation/reverted-undo";
const UNDO_EDIT_COMMAND: &str = "conversation.reverted.undo";
/// The chat's tier in the composer; it opens and closes the selector.
pub const TIER_BUTTON: &str = "conversation/tier-button";
/// This page's own command: open or close the tier selector.
pub const TIER_COMMAND: &str = "conversation.tier.toggle";
/// The open selector; choice `index` is the tier at that index of [`PermissionTier::ALL`].
pub const TIERS: &str = "conversation/tiers";
/// The question before everything is allowed.
pub const TIER_ASK: &str = "conversation/tier-ask";
/// Says that this system has no sandbox, whatever the tier.
pub const NO_OS_SANDBOX: &str = "conversation/no-os-sandbox";
/// The mode the chat plans in, while it is on.
pub const PLAN: &str = "conversation/plan";
const PLAN_COMMAND: &str = "conversation.plan.toggle";
/// 「清空」 over the messages that wait.
const CLEAR_QUEUE_COMMAND: &str = "conversation.queued.clear";
/// The folder of the chat, and on the first page those to go to.
pub const FOLDER: &str = "conversation/folder";
pub const FOLDERS: &str = "conversation/folders";
const CHOOSE_FOLDER_COMMAND: &str = "conversation.folder.choose";
/// The button that names files of the folder in the message.
pub const NAME_FILES: &str = "conversation/name-files";
const NAME_FILES_COMMAND: &str = "conversation.files.name";
/// The way to the extensions.
pub const PLUGINS: &str = "conversation/plugins";
const PLUGINS_COMMAND: &str = "conversation.plugins";
/// The button that has another engine take the place of one that does not answer.
pub const RESTART_ENGINE: &str = "conversation/restart-engine";
const RESTART_ENGINE_COMMAND: &str = "conversation.engine.restart";
/// The button that reads a chat again.
pub const READ_AGAIN: &str = "conversation/read-again";
const READ_AGAIN_COMMAND: &str = "conversation.read-again";

/// How full the context of the chat is, and the button that shows with what.
pub const CONTEXT_BUTTON: &str = "conversation/context";
const CONTEXT_COMMAND: &str = "conversation.context";
pub const CONTEXT_AMOUNT: &str = "conversation/context-amount";
/// What fills the context, and what was brought along.
pub const CONTEXT_GROUPS: &str = "conversation/context-groups";
pub const CONTEXT_SOURCES: &str = "conversation/context-sources";
/// The button that has the chat summed up.
pub const COMPACT: &str = "conversation/context-compact";
const COMPACT_COMMAND: &str = "conversation.context.compact";
/// The button that shows the figures of the chat.
pub const INFO_BUTTON: &str = "conversation/info";
const INFO_COMMAND: &str = "conversation.info";
pub const INFO_FIGURES: &str = "conversation/info-figures";
pub const EXPORT_MARKDOWN: &str = "conversation/export-markdown";
const EXPORT_MARKDOWN_COMMAND: &str = "conversation.export.markdown";
pub const EXPORT_JSON: &str = "conversation/export-json";
const EXPORT_JSON_COMMAND: &str = "conversation.export.json";
/// Where the last export is now.
pub const EXPORTED: &str = "conversation/exported";

/// Accessibility key of the search of the past chats; the shell routes typed text to it while focused.
pub const CHAT_SEARCH: &str = "conversation/sessions-search";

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
    /// The message waits for what was pressed of the extensions before it, and goes out by itself. It is taken back and
    /// followed like one that is held.
    FollowsExtensions,
    /// The message waits for the sign-in, which could not be read, and goes out by itself once that is. It is taken back
    /// and followed like one that is held.
    AwaitsAccount,
    /// The message waits for the disk, which did not take it, and goes out by itself once it does. It is taken back and
    /// followed like one that is held.
    AwaitsDisk,
    /// The message waits for the user, and nothing goes on with it by itself: it goes out with the next one. It is taken
    /// back while there is nothing else to send.
    Rests,
    Sending,
    /// The outcome is unknown, and nothing goes on with the message by itself. The user may have it looked up, and may
    /// send: as it is it goes out again under its own id, unless the engine has it.
    Reconciling,
    /// The engine definitely refused the last send and nothing was sent. The page says so and the
    /// user may edit the draft or send it again.
    Refused,
    /// The same of a press that has the last turn go on, which nobody wrote. It can be pressed again.
    TurnStays,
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

/// An engine that does not come in good time, or says nothing any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LateEngine {
    /// Since when it is waited for, in milliseconds since the epoch.
    pub since: i64,
    /// It takes the place of another one.
    pub is_another: bool,
    /// It has been so long that the user is offered to have it started anew.
    pub is_stuck: bool,
}

/// Whose tool it is, as the host verified it (ADR-041).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolSourceView {
    Builtin,
    /// It comes with this application.
    Bundled,
    Cloud,
    /// A connector the user added, by its name; empty when it has none.
    Connector(String),
    Plugin,
    /// Nothing vouches for it.
    Unknown,
}

/// What a chat waits for the user for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitsFor {
    /// Something is to be allowed or not.
    Decision,
    Answer,
}

/// Where a tool call stands, as the session projection reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatusView {
    /// Not finished yet (waiting to start or running).
    Running,
    /// The user is asked whether it may run.
    Waiting,
    Done,
    Error,
    /// The engine ended while it ran, and it may have done its work all the same.
    Unknown,
    /// The engine ended before the user allowed it.
    NotRun,
}

impl ToolStatusView {
    /// What there is to say of a call its engine left behind. It is marked like one that failed, and counted as none.
    const fn left_behind(self) -> Option<Message> {
        match self {
            Self::Unknown => Some(Message::ConversationToolUnknown),
            Self::NotRun => Some(Message::ConversationToolNotRun),
            Self::Running | Self::Waiting | Self::Done | Self::Error => None,
        }
    }
}

/// When something was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeView {
    pub began: Option<UtcTimestamp>,
    /// How many milliseconds it took; `None` while it goes on, and when that is not known.
    pub took: Option<i64>,
}

impl TimeView {
    /// When it began, for a clock.
    fn since(self) -> Option<i64> {
        self.began.map(|began| began.epoch_millis())
    }
}

/// Which model a subagent worked on, who pays for it, and the one asked for that was not used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubagentModelView {
    pub model: String,
    pub payer: Message,
    pub instead_of: Option<String>,
}

/// A call of a connector, with what opens the view the connector has for its result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorCallView {
    /// What the engine calls it.
    pub call: String,
    pub connector: String,
    pub tool: String,
    /// The icon the connector gives the tool.
    pub icon: Option<Picture>,
    pub view: Option<PreviewResourceRef>,
}

/// How a task of a connector stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStateView {
    Working,
    NeedsInput,
    Reconnecting,
    NeedsSignIn,
    /// The user ended it, and the connector did not say yet that it is over.
    Cancelling,
    /// The user wanted it ended, and nobody could tell the connector.
    NotCancelled,
    Done,
    Failed,
    Cancelled,
    /// Nobody has it any more, so what became of it is not known.
    Lost,
}

impl TaskStateView {
    const fn is_over(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled | Self::Lost)
    }
}

/// What a call of a connector goes on with in the background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskView {
    pub id: String,
    /// The tool whose call it goes on after.
    pub tool: String,
    pub state: TaskStateView,
    /// The user wants it ended, whatever that waits for: they are not asked again.
    pub is_ending: bool,
    /// How much of a hundred is done, where the connector says so.
    pub percent: Option<u8>,
    /// What the connector says of it.
    pub detail: Option<String>,
    pub result: Option<String>,
    /// What it made, by name.
    pub made: Vec<String>,
}

/// What a call that goes on is at, and how far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepProgress {
    pub does: Message,
    /// `3.5 MB / 12 MB`; empty when there is nothing to count.
    pub amount: String,
}

/// A connector the user has to sign in to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepSignIn {
    /// The one with the id `part` in an installed extension.
    Package { package: PackageId, scope: InstallScope, part: String },
    /// The one they wrote into the configuration under this name.
    Written(String),
}

/// One call of a tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCardView {
    /// The tool by its own name.
    pub name: String,
    pub source: ToolSourceView,
    /// What the call is about; `None` for a tool only its name is shown of.
    pub summary: Option<String>,
    /// The file it was to change or write. The words above are none to open it by.
    pub file: Option<String>,
    /// What the model says a command is for.
    pub purpose: Option<String>,
    /// Why it failed, in the words of the tool, and as far as that is known in ours.
    pub error: Option<Box<Excerpt<str>>>,
    pub cause: Option<FailureCause>,
    /// What it gave, for a tool whose step shows that.
    pub result: Option<Box<StepResult>>,
    /// Which model a subagent works on and who pays when different from the chat's own (or when a
    /// requested model was not used).
    pub work_model: Option<Box<SubagentModelView>>,
    /// The chat of the subagent it sent out.
    pub chat: Option<Box<SessionId>>,
    /// What became of the extension it looked for or installed.
    pub install: Option<Box<InstallView>>,
    /// The picture it has the cloud make.
    pub picture: Option<Box<MadePictureView>>,
    /// How far it is, for one that tells it.
    pub progress: Option<Box<StepProgress>>,
    /// The connector it could not use, for as long as the user has to sign in to that.
    pub sign_in: Option<Box<StepSignIn>>,
    /// Whether it ran somewhere else than on this computer.
    pub is_remote: bool,
    pub status: ToolStatusView,
    pub time: TimeView,
    /// Whether what belongs to it shows, for a tool the settings decide that of; any other folds by itself.
    pub expanded: Option<bool>,
    /// The calls of connectors in it.
    pub connector_calls: Vec<ConnectorCallView>,
    /// The tasks these go on with.
    pub tasks: Vec<TaskView>,
    /// The files it gave. They stand under the answer.
    pub given: Vec<GivenFileView>,
}

/// One row of a chat: a part of one of its messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineRowView {
    pub part: PartId,
    pub message: MessageId,
    /// Whether the message is one of the user.
    pub is_users: bool,
    /// Whether a turn begins with it: the first part of a message of the user, or the summary a shortened chat
    /// goes on from.
    pub begins_turn: bool,
    pub item: TimelineItemView,
}

/// What a row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimelineItemView {
    UserText {
        text: String,
    },
    /// What the user wrote, which may be nothing, and the comments on lines of the changes that went along.
    Commented {
        text: String,
        comments: Vec<SentComment>,
    },
    /// What was called by the name after a `/`, what was said to it and the text that was made of that.
    Called {
        call: QuestionCall,
        made: String,
        comments: Vec<SentComment>,
    },
    AssistantText {
        text: String,
        /// Whether the turn that runs still writes it.
        is_streaming: bool,
    },
    /// Among the rows only while reasoning summaries are shown.
    Reasoning {
        summary: String,
        time: TimeView,
        /// Whether the turn that runs still writes it.
        is_streaming: bool,
    },
    ToolCard(ToolCardView),
    Attachment(AttachmentChipView),
    CompactionSummary {
        summary: String,
    },
    TurnError(TurnErrorView),
    /// It was stopped before the answer was whole.
    Stopped {
        by_user: bool,
    },
    /// Nothing the user said: the turn before goes on because it was pressed that it is to.
    GoesOn,
}

/// What is known of a turn that failed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnErrorView {
    /// What whoever failed says of it, and what programs call it.
    pub message: String,
    pub code: String,
    pub cause: Option<FailureCause>,
    /// When there is more of the plan, on the clock of the user.
    pub returns: Option<String>,
    /// Whether the user has a key of their own for the model it was asked.
    pub own_key: bool,
}

/// A request to the model that did not go through and is made again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetryView {
    /// How often it is made with this time.
    pub attempt: u32,
    pub cause: Option<FailureCause>,
}

/// What the engine works as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentView {
    /// The agent of a permission tier.
    Tier(PermissionTier),
    /// The one that plans.
    Plan,
    /// Any other, by its name.
    Named(String),
}

/// What there is to say of a turn besides its rows. What is not known is not said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnView {
    /// From the question until its last answer was whole.
    pub time: TimeView,
    /// The time of day it was asked at, where the user is.
    pub hour: Option<String>,
    /// Who wrote the last answer: as what, of which provider by its id, with which model by its name.
    pub agent: Option<AgentView>,
    pub provider: Option<String>,
    pub model: Option<String>,
    /// How many tokens its answers took, and how much of a hundred of what was sent for them was kept from before.
    pub tokens: Option<u64>,
    pub kept: Option<u64>,
    /// Whether the last answer is whole.
    pub is_whole: bool,
    /// Whether the user stopped it, also where its engine was gone before it said so.
    pub is_stopped_by_user: bool,
    /// Whether files the user sent with its question can go out once more.
    pub files_go_again: bool,
    /// The files it left.
    pub files: Vec<TurnFileView>,
}

/// A file a turn made or changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnFileView {
    /// The way to it from the folder of the chat.
    pub path: String,
    pub name: String,
    pub much: Option<FileMuch>,
    pub opens: bool,
}

/// How large a file is, or how many of its lines came and went where it is not there any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileMuch {
    Bytes(u64),
    Lines { added: u32, removed: u32 },
}

/// Where the timeline is scrolled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimelineAnchor {
    #[default]
    FollowTail,
    /// The row at this index of the conversation is where the window is.
    Pinned { item: usize },
}

/// The rows around the place a window is at in a chat of `total_rows` rows. There are always
/// [`VIEWPORT_ROWS`] of them if the chat has as many.
pub fn viewport(total_rows: usize, anchor: TimelineAnchor) -> Range<usize> {
    let last_full = total_rows.saturating_sub(VIEWPORT_ROWS);
    let start = match anchor {
        TimelineAnchor::FollowTail => last_full,
        TimelineAnchor::Pinned { item } => item.saturating_sub(ROWS_BEFORE).min(last_full),
    };
    start..start.saturating_add(VIEWPORT_ROWS).min(total_rows)
}

/// One follow-up waiting in the session queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedPromptView {
    pub id: InboxItemId,
    pub text: String,
    pub delivery: PromptDelivery,
    /// How many review comments go along with this queued message.
    pub comments: usize,
    /// What the files are called that go along with it. One nobody named has an empty name.
    pub files: Vec<String>,
    /// The tier this message will run in when different from the chat's current tier.
    pub tier: Option<PermissionTier>,
    /// Still on its way to the engine (not yet taken into the engine's inbox).
    pub is_on_its_way: bool,
    /// It came back while something newer was written, and goes nowhere until the user says so.
    pub is_unsent: bool,
    /// Queued via another path (no kept submission) and remains in a retiring engine fence.
    pub stays_in_old_engine: bool,
}

/// A message that is on its way to the engine. The page shows it as a question of the chat at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendingView {
    /// The id it will have in the chat.
    pub message: MessageId,
    pub text: String,
    /// The comments on lines of the changes that go along.
    pub comments: Vec<SentComment>,
    pub attachments: Vec<AttachmentChipView>,
    /// Something comes before it.
    pub waits: bool,
    /// The user did not write it but pressed that the last turn is to go on.
    pub goes_on: bool,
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
    /// Which subagent asks; `None` for the chat itself.
    pub source: Option<String>,
    pub scope_detail: String,
    pub risk: RiskClassification,
    pub allow_always: bool,
}

/// Who asks for something, as the application knows it. What a tool says of itself is no part of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AskerView {
    /// The application, as the part of it that is named.
    Own(Message),
    /// A connector somebody else supplies, by the name it is registered under.
    Connector(String),
    /// Anything else that is not proven to be ours.
    ThirdParty,
    /// Nobody can say.
    Unknown,
}

/// What an approval is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalSubjectView {
    pub icon: IconName,
    /// What is to be done; `None` for a connection to `target`.
    pub does: Option<Message>,
    /// With what: a command, files, a tool.
    pub target: String,
    pub from: AskerView,
}

/// One line of the list the composer opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferLineView {
    pub icon: OfferIcon,
    pub look: OfferLook,
    pub name: String,
    pub detail: String,
    /// Where it comes from.
    pub tag: Option<Message>,
    /// Whether that is the user.
    pub is_own: bool,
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
    /// Whether it is about what a message can mention, and not about commands.
    pub are_mentions: bool,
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

/// One part of what fills the context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextPartView {
    pub name: Message,
    pub tokens: u64,
    pub amount: String,
}

/// Something the chat was given besides what was said in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextSourceView {
    pub icon: IconName,
    pub name: String,
    pub kind: Message,
    /// How much of the context it takes, if that is known.
    pub amount: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextDetailView {
    pub parts: Vec<ContextPartView>,
    /// What is left; `None` when it is not known how much there is.
    pub left: Option<ContextPartView>,
    pub sources: Vec<ContextSourceView>,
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

/// Whether what was said in the chat is known here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryView {
    #[default]
    Known,
    Reading,
    /// It could not be read.
    Unread,
}

/// The mode the chat plans in before it does something.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlanView {
    pub is_on: bool,
    /// Why it does not hold now.
    pub locked: Option<String>,
}

/// A folder the next chat can be about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderView {
    pub folder: CanonicalDirectory,
    pub name: String,
    /// Whether chats begin in it when nobody chose another.
    pub is_default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    /// The language of the page.
    pub locale: Locale,
    pub session: Option<SessionId>,
    /// What the chat is called; `None` for one without a name.
    pub title: Option<String>,
    pub history: HistoryView,
    /// How many rows the conversation has to show.
    pub total_rows: usize,
    pub anchor: TimelineAnchor,
    /// The rows of whole turns around that place, beginning with the row at `first_row` of the chat.
    pub timeline: Vec<TimelineRowView>,
    pub first_row: usize,
    /// What there is to say of their turns, by the message each begins with.
    pub turns: BTreeMap<MessageId, TurnView>,
    /// The last thing the user said. Another one takes the page to its end.
    pub newest: Option<String>,
    pub execution: ExecutionView,
    /// What the chat waits for the user for, whether or not the page shows the card of it.
    pub waits_for: Option<WaitsFor>,
    /// What keeps the answer that runs from going on.
    pub held_up_by: Option<Message>,
    pub retries: Option<RetryView>,
    /// The tasks the assistant plans to do and is not through with.
    pub tasks: Vec<PlannedTask>,
    /// In the order they were sent.
    pub sending: Vec<SendingView>,
    pub queued: Vec<QueuedPromptView>,
    /// Where the chat goes on from when that is not its end.
    pub checkpoint: Option<CheckpointView>,
    /// Whether the engine is being asked to take the chat back or forward again.
    pub moving: bool,
    /// It goes back to one of its messages once its turn ends. Another press takes the place of that.
    pub goes_back_later: bool,
    pub approval: Option<InlineApprovalView>,
    /// What `approval` is about, when the engine asks.
    pub approval_subject: Option<ApprovalSubjectView>,
    pub draft: String,
    /// The input method's open composition, shown after the draft and not part of it.
    pub preedit: Option<String>,
    pub attachments: Vec<AttachmentChipView>,
    /// How the model that is chosen gets the pictures among them.
    pub picture_route: PictureRoute,
    /// The picture that is looked at large, of a message or over the text.
    pub looks_at: Option<LargePictureView>,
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
    pub plan: PlanView,
    pub models: ModelsView,
    /// The folder of the chat; `None` for the one of the application.
    pub folder: Option<CanonicalDirectory>,
    pub folder_name: String,
    /// Where the next chat can begin.
    pub folders: Vec<FolderView>,
    /// The past chats the search left, the one used last first; `None` while their list is closed.
    pub chats: Option<Vec<ChatView>>,
    /// Whether those of earlier are still on their way.
    pub chats_loading: bool,
    /// What was typed into the search field of the list.
    pub chat_query: String,
    /// The question that waits for the user, or waited too long.
    pub elicitation: Option<ElicitationView>,
    /// The subagents at work for this chat, also after the turn that sent them out.
    pub helpers: Vec<HelperView>,
    /// Whom this chat works for, when it is a subagent's.
    pub parent: Option<ParentView>,
    /// Why what the user configured has no effect, or not all of it.
    pub unconfigured: Option<String>,
    /// The engine, while it is late. That is said where something on the page waits for it.
    pub late: Option<LateEngine>,
    /// Whether there is a recording in the preview of this window, which plays from a time an answer names.
    pub has_recording: bool,
}

impl ViewProps {
    /// An empty conversation with nothing pending.
    pub fn new(session: Option<SessionId>) -> Self {
        Self {
            locale: Locale::default(),
            session,
            title: None,
            history: HistoryView::Known,
            total_rows: 0,
            anchor: TimelineAnchor::FollowTail,
            timeline: Vec::new(),
            first_row: 0,
            turns: BTreeMap::new(),
            newest: None,
            execution: ExecutionView::Idle,
            waits_for: None,
            held_up_by: None,
            retries: None,
            tasks: Vec::new(),
            sending: Vec::new(),
            queued: Vec::new(),
            checkpoint: None,
            moving: false,
            goes_back_later: false,
            approval: None,
            approval_subject: None,
            draft: String::new(),
            preedit: None,
            attachments: Vec::new(),
            picture_route: PictureRoute::Unsure,
            looks_at: None,
            comments: Vec::new(),
            offers: None,
            context: None,
            info: None,
            attachment_input: String::new(),
            submission: SubmissionState::Idle,
            tier: Some(PermissionTier::default()),
            choosing_tier: false,
            os_sandbox: true,
            plan: PlanView::default(),
            models: ModelsView::default(),
            folder: None,
            folder_name: String::new(),
            folders: Vec::new(),
            chats: None,
            chats_loading: false,
            chat_query: String::new(),
            elicitation: None,
            helpers: Vec::new(),
            parent: None,
            unconfigured: None,
            late: None,
            has_recording: false,
        }
    }

    /// Whatever became of the last message the next one can be sent, but not while that is just going out. A file or a
    /// comment alone is one as well.
    fn can_send(&self) -> bool {
        let is_free = self.submission != SubmissionState::Sending;
        is_free && (!self.draft.trim().is_empty() || !self.attachments.is_empty() || !self.comments.is_empty())
    }

    /// Whether there is a running answer or a subagent to end, or a message that waits to take back.
    fn can_stop(&self) -> bool {
        let is_kept = self.waits() || self.submission == SubmissionState::Rests;
        self.running() || is_kept || self.helpers.iter().any(|helper| !helper.is_stopping)
    }

    /// Whether a message waits to be sent, and goes out by itself.
    const fn waits(&self) -> bool {
        matches!(
            self.submission,
            SubmissionState::Held
                | SubmissionState::Follows
                | SubmissionState::FollowsExtensions
                | SubmissionState::AwaitsAccount
                | SubmissionState::AwaitsDisk
        )
    }

    const fn running(&self) -> bool {
        matches!(self.execution, ExecutionView::Running)
    }

    /// Whether the page only greets: there is no chat yet.
    fn is_first(&self) -> bool {
        self.session.is_none() && self.total_rows == 0 && self.sending.is_empty()
    }

    /// The rows of the chat the page has.
    pub fn rows(&self) -> Range<usize> {
        self.first_row..self.first_row.saturating_add(self.timeline.len())
    }

    /// The rows the turns of the page begin with.
    pub fn begin_turns(&self) -> impl Iterator<Item = &TimelineRowView> {
        turns::starts(&self.timeline).map(|start| &self.timeline[start])
    }

    /// The row the part marked with the upper half of `index` stands in, and the number behind that.
    fn pressed(&self, index: usize) -> Option<(&TimelineRowView, usize)> {
        let number = index & turns::NUMBER;
        let is_marked = |row: &&TimelineRowView| turns::mark(&row.part) == index - number;
        self.timeline.iter().find(is_marked).map(|row| (row, number))
    }

    /// The anchor after `scroll`: it stays where it is if the page has no such turn.
    pub fn scrolled(&self, scroll: TimelineScroll) -> TimelineAnchor {
        match scroll {
            TimelineScroll::Latest => TimelineAnchor::FollowTail,
            TimelineScroll::Around(turn) => {
                let start = turns::starts(&self.timeline).nth(turn);
                start.map_or(self.anchor, |start| TimelineAnchor::Pinned { item: self.first_row + start })
            }
        }
    }
}

/// Where the user scrolled a chat to. The place is the host's to keep: it stores [`ViewProps::scrolled`] as the
/// next [`ViewProps::anchor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimelineScroll {
    /// The turn at this index of those the page has is the first in view.
    Around(usize),
    /// The end is in view, and stays so when something is added.
    Latest,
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
    /// Have the last turn go on where it ended too early, whatever is in the composer.
    GoOn,
    /// End the running answer, or take back the message that still waits.
    Stop,
    /// Check read-only whether the last send was accepted.
    ReconcileNow,
    /// Send a queued follow-up at once, whatever the chat does now.
    SteerQueued(InboxItemId),
    /// Go on writing a queued follow-up: it is in the composer again once the engine does not have it any more.
    TakeBackQueued(InboxItemId),
    /// Withdraw a queued follow-up before it is delivered.
    CancelQueued(InboxItemId),
    /// Take the chat back to before this message and put its text into the composer.
    EditMessage(MessageId),
    /// Leave the chat as it was before it was taken back.
    UndoEdit,
    OpenPreview(PreviewResourceRef),
    /// Do that with the picture of this call.
    Picture {
        part: PartId,
        press: PicturePress,
    },
    /// Open a block of an answer by itself in the preview: its text, and the words after its fence.
    OpenBlock {
        info: String,
        source: String,
    },
    /// Keep the numbers of a table or a chart as a file: the answer it is in, and what its button sent.
    SaveTable {
        text: String,
        number: usize,
    },
    /// Keep the picture of an answer as a file: where the answer says it is.
    SavePicture(String),
    /// Play the recording in the preview from this second on.
    PlayFrom(u32),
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
    /// Take the attachment with this address off the draft.
    RemoveAttachment(String),
    /// Look at the picture of this file large ([`AttachmentChipView::id`]).
    OpenPicture(String),
    ClosePicture,
    /// Ask the assistant to read this file of a message, with the file once more: the user sends that.
    AskToRead {
        message: MessageId,
        part: PartId,
    },
    /// Go to the line this one of [`ViewProps::comments`] is about.
    ShowComment(CommentId),
    RemoveComment(CommentId),
    /// Open the tier selector, or close it again.
    ToggleTiers,
    /// Send the next messages of this chat in this tier.
    SelectTier(PermissionTier),
    /// Open or fold the card of this tool call.
    ToggleToolCard(PartId),
    /// End the task of this name a connector goes on with.
    CancelTask(String),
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
    /// What the page has around the chat.
    Page(PageAction),
}

impl FeatureAction {
    /// What of the page it was pressed on it counts for. The answers to a card and to a question go to exactly the
    /// one that was drawn.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::Send | Self::SendWith(_) | Self::GoOn | Self::SteerQueued(_) | Self::Compact => {
                &[DrawnFor::Account, DrawnFor::Chat]
            }
            Self::Picture { .. } => &[DrawnFor::Account, DrawnFor::Chat],
            Self::Page(action) => action.depends_on(),
            Self::EditDraft(_)
            | Self::Stop
            | Self::TakeBackQueued(_)
            | Self::CancelQueued(_)
            | Self::EditMessage(_)
            | Self::UndoEdit
            | Self::Attach
            | Self::ChooseFiles
            | Self::PickOffer(_)
            | Self::ExportMarkdown
            | Self::ExportJson
            | Self::RemoveAttachment(_)
            | Self::OpenPicture(_)
            | Self::AskToRead { .. }
            | Self::RemoveComment(_)
            | Self::SelectTier(_) => &[DrawnFor::Chat],
            Self::ReconcileNow
            | Self::OpenPreview(_)
            | Self::OpenBlock { .. }
            | Self::SaveTable { .. }
            | Self::SavePicture(_)
            | Self::PlayFrom(_)
            | Self::OpenLink(_)
            | Self::AnswerApproval(_)
            | Self::ClosePicture
            | Self::ToggleContext
            | Self::ToggleInfo
            | Self::ShowComment(_)
            | Self::ToggleTiers
            | Self::ToggleToolCard(_)
            | Self::CancelTask(_)
            | Self::NewChat
            | Self::ToggleChats
            | Self::OpenChat(_)
            | Self::PickElicitation { .. }
            | Self::OpenElicitationPage { .. }
            | Self::SubmitElicitation
            | Self::CancelElicitation => &[],
        }
    }
}

/// What a press on the page asks for beside the chat itself: the models, the folders, the extensions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageAction {
    /// Open the list of models, or close it again.
    ToggleModels,
    SelectModel(ModelKey),
    /// How much the model thinks; `None` leaves that to it.
    SelectEffort(Option<ReasoningVariantId>),
    /// Add models of someone else.
    AddProvider,
    /// Give this provider a key.
    EnterKey(ProviderId),
    /// Get the models that wait for that.
    SignIn,
    /// Get the models that wait for money.
    /// Pay something in, on the page of the platform for that.
    TopUp,
    /// Go on beyond what the plan gives, which is allowed on the page of the account.
    PayOver,
    OpenSettings,
    /// Ask again what the account has.
    ReadAccount,
    /// Ask again which models there are.
    ReadLists,
    TogglePlan,
    /// Begin the next chat in this folder.
    OpenFolder(CanonicalDirectory),
    /// Ask the system for a folder to begin the next chat in.
    ChooseFolder,
    /// Name files of the folder in the message.
    NameFiles,
    /// Go on writing in the composer.
    Write,
    OpenPlugins,
    /// Show the page of this installed extension.
    ShowPackage {
        package: PackageId,
        scope: InstallScope,
    },
    /// Do something about what keeps it from working.
    SolvePackage {
        package: PackageId,
        scope: InstallScope,
    },
    /// Sign in to the connector a step could not use.
    SignInConnector(StepSignIn),
    /// Read what was said in the chat again.
    ReadAgain,
    /// Take back every message that waits.
    ClearQueue,
    /// Say what the form still lacks.
    NameMissing,
    /// Open the file of the configuration that has no effect.
    OpenConfiguration,
    /// Have another engine take the place of the one that does not answer.
    RestartEngine,
}

impl PageAction {
    /// What of the page it was pressed on it counts for.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::SelectModel(_) | Self::SelectEffort(_) | Self::TogglePlan | Self::NameFiles | Self::ClearQueue => {
                &[DrawnFor::Chat]
            }
            Self::ToggleModels
            | Self::AddProvider
            | Self::EnterKey(_)
            | Self::SignIn
            | Self::TopUp
            | Self::PayOver
            | Self::OpenSettings
            | Self::ReadAccount
            | Self::ReadLists
            | Self::OpenFolder(_)
            | Self::ChooseFolder
            | Self::OpenPlugins
            | Self::Write
            | Self::ShowPackage { .. }
            | Self::SolvePackage { .. }
            | Self::SignInConnector(_)
            | Self::ReadAgain
            | Self::NameMissing
            | Self::OpenConfiguration
            | Self::RestartEngine => &[],
        }
    }
}

/// Whether `card` is what is drawn for `approval` when that says itself what it is about.
pub fn is_card_of(card: &Node, approval: &InlineApprovalView, catalog: &I18nCatalog) -> bool {
    <&ApprovalDockCard>::try_from(card).is_ok_and(|card| *card == approval_card(approval, None, catalog))
}

/// The approval card node, shared by the conversation dock and the cross-page overlay.
pub fn approval_card_node(
    approval: &InlineApprovalView,
    subject: Option<&ApprovalSubjectView>,
    locale: Locale,
) -> Node {
    approval_card(approval, subject, &I18nCatalog::new(locale)).into()
}

/// The approval the engine or the application waits for.
fn approval_card(
    approval: &InlineApprovalView,
    subject: Option<&ApprovalSubjectView>,
    catalog: &I18nCatalog,
) -> ApprovalDockCard {
    let part = |part: &str| format!("{APPROVAL}:{part}");
    let is_connection = subject.is_some_and(|subject| subject.does.is_none());
    let card = match subject {
        Some(_) if is_connection => ApprovalDockCard::new(APPROVAL, Message::ApprovalAskConnection),
        Some(_) => ApprovalDockCard::new(APPROVAL, Message::ApprovalAsk),
        None => ApprovalDockCard::new(APPROVAL, approval.title.clone()),
    };
    let card = card.icon(subject.map_or(IconName::Shield, |subject| subject.icon));
    let mut about = Vec::new();
    if let Some(subject) = subject {
        let target = match subject.does {
            Some(Message::ApprovalStartsTask) => catalog.filled(Message::ApprovalDelegatesTo, &subject.target),
            _ => subject.target.clone(),
        };
        about.push(ApprovalTarget::new(part("target"), target).what(subject.does).into());
    }
    if !approval.scope_detail.is_empty() {
        about.push(Text::new(part("scope"), approval.scope_detail.clone()).secondary().into());
    }
    let from = subject.map(|subject| {
        let (words, mark) = match &subject.from {
            AskerView::Own(part) => (ChoiceLabel::from(*part), IconName::Monitor),
            // The name does not stand alone: a connector may be called like the application.
            AskerView::Connector(name) => {
                (format!("{} · {name}", catalog.text(Message::StepOfConnector)).into(), IconName::Plug)
            }
            AskerView::ThirdParty => (Message::StepFromThirdParty.into(), IconName::Plug),
            AskerView::Unknown => (Message::ApprovalAskerUnknown.into(), IconName::Info),
        };
        ApprovalProvenance::new(part("from"), words).mark(mark).into()
    });
    let card = card
        .risk(approval.risk)
        .children(about)
        .provenance(helpers::source(part("source"), approval.source.as_ref()).into_iter().chain(from).collect())
        .deny(Command::ApprovalDeny)
        .allow_once(Command::ApprovalAllowOnce)
        .first();
    if approval.allow_always { card.allow_always(Command::ApprovalAllowAlways) } else { card }
}

/// Says that the chat was taken back, what the next prompt does to the rest, and the way back to its end.
fn checkpoint_line(checkpoint: &CheckpointView, is_moving: bool) -> DockLine {
    let undo = Button::ghost(UNDO_EDIT, Message::ConversationRevertedUndo).sm().press(UNDO_EDIT_COMMAND);
    let line = DockLine::new(REVERTED, Message::ConversationReverted).action(undo.enabled(!is_moving));
    match &checkpoint.detail {
        Some(detail) => line.detail(REVERTED_DETAIL, detail.clone()),
        None => line,
    }
}

/// What stands in place of the messages while there are none.
fn notice(props: &ViewProps) -> Option<ChatNotice> {
    let name = props.title.clone().map_or(ChoiceLabel::from(Message::ConversationUntitled), ChoiceLabel::from);
    Some(match props.history {
        _ if !props.timeline.is_empty() || !props.sending.is_empty() => return None,
        // What was said is about to arrive.
        HistoryView::Known if props.newest.is_some() && props.checkpoint.is_none() => return None,
        HistoryView::Known => ChatNotice::new("conversation/begins", name).hint(Message::ConversationEmptyHint),
        HistoryView::Reading => ChatNotice::new("conversation/reading", Message::ConversationReading).busy(),
        HistoryView::Unread => {
            let unread = ChatNotice::new("conversation/unread", Message::ConversationUnread);
            match props.execution {
                // The composer says why, and has the button.
                ExecutionView::Disconnected { pending_reconcile: false } => unread,
                _ => unread.retry(READ_AGAIN, Message::ShellRetry, READ_AGAIN_COMMAND),
            }
        }
    })
}

fn unconfigured(why: &str) -> Banner {
    let open = Button::new("home/configuration-open", Message::ConfigurationOpen).sm().press(CONFIGURATION_COMMAND);
    let banner = Banner::new(CONFIGURATION, Tone::Warning, Message::ConfigurationNotInEffect);
    banner.detail(why.to_owned()).actions(nodes![open])
}

pub fn view(props: &ViewProps) -> Node {
    let catalog = I18nCatalog::new(props.locale);
    let composer = nodes![composer::node(props, &catalog)];
    let question = props.elicitation.as_ref().map(elicitation::node);
    let approval = props.approval.as_ref();
    let approval = approval.map(|asked| approval_card(asked, props.approval_subject.as_ref(), &catalog).into());
    let checkpoint = props.checkpoint.as_ref().map(|checkpoint| checkpoint_line(checkpoint, props.moving).into());
    let goes_back = props.goes_back_later.then(|| DockLine::new(GOES_BACK, Message::ConversationGoesBackLater).into());
    let tasks = (!props.tasks.is_empty()).then(|| TaskList::new(TASKS, props.tasks.clone()).into());
    let asked = [approval, question, tasks, checkpoint, goes_back].into_iter().flatten();
    let cards: Vec<Node> = helpers::nodes(&props.helpers, props.parent.as_ref()).into_iter().chain(asked).collect();
    if props.is_first() {
        let page = ChatPage::first(ROOT, Message::HomeGreeting).cards(cards).composer(composer);
        return match &props.unconfigured {
            Some(why) => page.notice(nodes![unconfigured(why)]).into(),
            None => page.into(),
        };
    }
    let rows = props.rows();
    let id = props.session.as_ref().map(ToString::to_string).unwrap_or_default();
    ChatPage::chat(ROOT, id, Message::ConversationTimelineLabel)
        .more(rows.start > 0, rows.end < props.total_rows)
        .around(TURNS)
        .latest(LATEST_COMMAND)
        .newest(props.newest.clone())
        .foot(Message::ComposerDisclaimer)
        .notice(notice(props).into_iter().map(Node::from).collect())
        .turns(turns::nodes(props, &catalog))
        .cards(cards)
        .composer(composer)
        .into()
}

/// The action a press asks for, judged against the props it was drawn from. A press the
/// page would not offer now (a disabled control, a gone row) asks for nothing.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    if let Some(action) = props.elicitation.as_ref().and_then(|asked| elicitation::intent_action(asked, intent)) {
        return Some(action);
    }
    if let Some(action) = helpers::intent_action(&props.helpers, props.parent.as_ref(), intent) {
        return Some(action);
    }
    if let Some(action) = failure::intent_action(&props.timeline, intent) {
        return Some(action);
    }
    if let Some(action) = page_action(props, intent) {
        return Some(FeatureAction::Page(action));
    }
    if let Some(action) = attachments::intent_action(props, intent) {
        return Some(action);
    }
    match intent {
        UiIntent::Command(GO_ON_COMMAND) => ending::can_go_on(props).then_some(FeatureAction::GoOn),
        UiIntent::Command(CHOOSE_FILES_COMMAND) => Some(FeatureAction::ChooseFiles),
        UiIntent::Command(CONTEXT_COMMAND) => props.context.as_ref().map(|_| FeatureAction::ToggleContext),
        UiIntent::Command(COMPACT_COMMAND) => {
            let detail = props.context.as_ref()?.detail.as_ref()?;
            detail.can_compact.then_some(FeatureAction::Compact)
        }
        UiIntent::Command(INFO_COMMAND) => props.session.as_ref().map(|_| FeatureAction::ToggleInfo),
        UiIntent::Command(EXPORT_MARKDOWN_COMMAND) => {
            record::can_export(props).then_some(FeatureAction::ExportMarkdown)
        }
        UiIntent::Command(EXPORT_JSON_COMMAND) => record::can_export(props).then_some(FeatureAction::ExportJson),
        UiIntent::Command(TIER_COMMAND) => Some(FeatureAction::ToggleTiers),
        UiIntent::Command(UNDO_EDIT_COMMAND) => {
            (props.checkpoint.is_some() && !props.moving).then_some(FeatureAction::UndoEdit)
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
            Command::AccountSignIn => {
                (props.submission == SubmissionState::AwaitsAccount).then_some(FeatureAction::Page(PageAction::SignIn))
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
        UiIntent::Choose { listbox: QUEUE, index } => {
            let queued = props.queued.get(index / 3).filter(|queued| !queued.is_on_its_way)?;
            let does = [FeatureAction::SteerQueued, FeatureAction::TakeBackQueued, FeatureAction::CancelQueued];
            Some(does[index % 3](queued.id.clone()))
        }
        UiIntent::Choose { listbox: OFFERS, index } => {
            let mut lines = props.offers.as_ref()?.groups.iter().flat_map(|group| &group.lines);
            lines.nth(index).filter(|line| line.enabled).map(|_| FeatureAction::PickOffer(index))
        }
        UiIntent::Choose { listbox: COMMENTS, .. } => comments::intent_action(&props.comments, intent),
        UiIntent::Choose { listbox: TIERS, index } => {
            PermissionTier::ALL.get(index).copied().map(FeatureAction::SelectTier)
        }
        UiIntent::Choose { listbox: EDIT, index } => match props.pressed(index)? {
            (
                TimelineRowView {
                    message,
                    item:
                        TimelineItemView::UserText { .. }
                        | TimelineItemView::Commented { .. }
                        | TimelineItemView::Called { .. }
                        | TimelineItemView::Attachment(_),
                    ..
                },
                _,
            ) if !props.moving => Some(FeatureAction::EditMessage(message.clone())),
            _ => None,
        },
        UiIntent::Choose { listbox: STEPS, index } => match props.pressed(index)? {
            (TimelineRowView { part, item: TimelineItemView::ToolCard(card), .. }, _) => {
                card.expanded.map(|_| FeatureAction::ToggleToolCard(part.clone()))
            }
            _ => None,
        },
        UiIntent::Choose { listbox: listbox @ (VIEWS | CONNECTOR_TASKS), index } => {
            let (TimelineRowView { item: TimelineItemView::ToolCard(card), .. }, number) = props.pressed(index)? else {
                return None;
            };
            if listbox == VIEWS {
                return card.connector_calls.get(number)?.view.clone().map(FeatureAction::OpenPreview);
            }
            let task = card.tasks.get(number)?;
            (!task.state.is_over() && !task.is_ending).then(|| FeatureAction::CancelTask(task.id.clone()))
        }
        UiIntent::Choose { listbox: listbox @ (LINKS | FIGURES | TABLES | PICTURES | TIMES), index } => {
            let (row, number) = props.pressed(index)?;
            let text = match &row.item {
                TimelineItemView::ToolCard(card) => {
                    let Some(StepResult::Pages(pages)) = card.result.as_deref() else { return None };
                    return pages.all.get(number).map(|page| FeatureAction::OpenLink(page.url.clone()));
                }
                TimelineItemView::AssistantText { text, .. } => text,
                TimelineItemView::CompactionSummary { summary } => summary,
                _ => return None,
            };
            match listbox {
                TIMES if props.has_recording => u32::try_from(number).ok().map(FeatureAction::PlayFrom),
                TIMES => None,
                LINKS => markdown_link(text, number).map(FeatureAction::OpenLink),
                TABLES => Some(FeatureAction::SaveTable { text: text.clone(), number }),
                PICTURES => markdown_pictures(text).into_iter().nth(number).map(FeatureAction::SavePicture),
                _ => markdown_block(text, number).map(|(info, source)| FeatureAction::OpenBlock { info, source }),
            }
        }
        UiIntent::Choose { listbox: pictures::MADE_PICTURES, index } => {
            let (row, number) = props.pressed(index)?;
            let press = pictures::pressed(row, number)?;
            Some(FeatureAction::Picture { part: row.part.clone(), press })
        }
        UiIntent::Choose { listbox: OPENS, index } => match &props.pressed(index)?.0.item {
            TimelineItemView::ToolCard(card) => steps::opens(card).map(|(_, action)| action),
            _ => None,
        },
        UiIntent::Choose { listbox: FILES, index } => {
            let (row, number) = props.pressed(index)?;
            files::pressed(props.turns.get(&row.message)?, number).map(FeatureAction::OpenLink)
        }
        UiIntent::Choose { listbox: GIVEN, index } => {
            let (row, number) = props.pressed(index)?;
            given::pressed(row, number)
        }
        // Where the user scrolled is no action of the page (see `scroll_intent`).
        UiIntent::Choose { .. } | UiIntent::Placed { .. } | UiIntent::Terminal { .. } | UiIntent::Diff { .. } => None,
    }
}

/// What a press asks for beside the chat itself.
fn page_action(props: &ViewProps, intent: UiIntent) -> Option<PageAction> {
    if let Some(action) = models::intent_action(&props.models, intent) {
        return Some(action);
    }
    match intent {
        UiIntent::Command(PLAN_COMMAND) => {
            (props.plan.is_on || props.plan.locked.is_none()).then_some(PageAction::TogglePlan)
        }
        UiIntent::Command(CHOOSE_FOLDER_COMMAND) => Some(PageAction::ChooseFolder),
        UiIntent::Command(NAME_FILES_COMMAND) => Some(PageAction::NameFiles),
        UiIntent::Command(WRITE_COMMAND) => Some(PageAction::Write),
        UiIntent::Command(PLUGINS_COMMAND) => Some(PageAction::OpenPlugins),
        UiIntent::Command(READ_AGAIN_COMMAND) => Some(PageAction::ReadAgain),
        UiIntent::Command(CLEAR_QUEUE_COMMAND) => Some(PageAction::ClearQueue),
        UiIntent::Command(CONFIGURATION_COMMAND) => {
            props.unconfigured.is_some().then_some(PageAction::OpenConfiguration)
        }
        UiIntent::Command(RESTART_ENGINE_COMMAND) => {
            props.late.is_some_and(|late| late.is_stuck).then_some(PageAction::RestartEngine)
        }
        UiIntent::Choose { listbox: SIGN_INS, index } => match &props.pressed(index)?.0.item {
            TimelineItemView::ToolCard(card) => card.sign_in.as_deref().cloned().map(PageAction::SignInConnector),
            _ => None,
        },
        UiIntent::Choose { listbox: INSTALLS, index } => match props.pressed(index)? {
            (TimelineRowView { item: TimelineItemView::ToolCard(call), .. }, number) => {
                call.install.as_ref()?.pressed(number)
            }
            _ => None,
        },
        // A chat stays in its folder.
        UiIntent::Choose { listbox: FOLDERS, index } if props.is_first() => {
            props.folders.get(index).map(|entry| PageAction::OpenFolder(entry.folder.clone()))
        }
        _ => None,
    }
}

/// Where the user scrolled the chat to, if `intent` says so.
pub fn scroll_intent(props: &ViewProps, intent: UiIntent) -> Option<TimelineScroll> {
    match intent {
        UiIntent::Command(LATEST_COMMAND) => Some(TimelineScroll::Latest),
        UiIntent::Choose { listbox: TURNS, index } => {
            turns::starts(&props.timeline).nth(index).map(|_| TimelineScroll::Around(index))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
