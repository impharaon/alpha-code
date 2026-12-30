//! Session timeline projection (writer `message-projection`, AC-08, AC-06).
//!
//! The timeline is a projection of what the engine reports: live events and history snapshots.
//! Messages and parts are keyed by id, so a message is shown once however often it is reported.
//! Every event carries the engine generation and a sequence number; within a generation a part
//! keeps the sequence of its last write and an older event for it is dropped. An event of an older
//! generation is dropped.
//!
//! Reconnecting is snapshot-first: after the stream drops, live events are buffered until a
//! history snapshot arrives. The snapshot is the base; buffered events newer than the snapshot are
//! applied on top and older ones are dropped (the snapshot already contains them).
//!
//! Within one generation sequences only move forward. A snapshot older than live events the
//! timeline already applied adds the history it lacks, but never rolls back what those newer
//! events wrote: the execution status, a dequeued or newly queued inbox item, a removed message or
//! part, or a part's newer content. A snapshot of a newer generation replaces the timeline.

mod facts;
mod given;
mod reading;
mod rows;

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{EngineGeneration, InboxItemId, MessageId, PartId, SessionId, TurnId, WindowId};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::session::FailureCause;

use crate::dock::{InboxEvent, QueuedPrompt, SessionDock};
use crate::media_prefetch::{AttachmentClass, classify_attachment};
use crate::service::attached_again;
use crate::tool_display::{ReportedToolCall, ToolDisplaySnapshotV1, TrustedBindingSet};
use crate::{AttachmentRef, LastAgent, LastModel};

pub use facts::{MessageFacts, SaidAs, Span, TokenCount, TurnFacts, TurnPhase};
pub use given::{FileSource, StoredFile, given_part};
pub use reading::{FileReading, FileState, ReaderState, ReadingFault, ReadingOutcome};
pub use rows::TimelineRow;

/// Most live events kept while a snapshot is awaited. Beyond it the snapshot cannot be completed
/// and another one is needed.
pub const MAX_BUFFERED_EVENTS: usize = 2048;

/// Position of an event in the engine's stream of one generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EventSeq(u64);

impl EventSeq {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(&self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MessageRole {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPart {
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReasoningPart {
    pub summary: String,
    pub time: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCallPart {
    pub display: ToolDisplaySnapshotV1,
}

/// A file a message carries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttachmentPart {
    pub mime: String,
    pub url: String,
    pub filename: Option<String>,
    /// How many bytes went out, or are there for the reader.
    pub size: Option<u64>,
    /// The connector of this computer that reads it when the model asks for it. `None` for one that went along in the
    /// message itself.
    pub reader: Option<&'static str>,
}

impl AttachmentPart {
    pub fn class(&self) -> AttachmentClass {
        classify_attachment(self.filename.as_deref().unwrap_or(&self.url), &self.mime)
    }

    /// The address that has what was sent, which is one that carries it itself. What lies at a path by now may be another
    /// file.
    pub fn as_sent(&self) -> Option<&str> {
        Some(self.url.as_str()).filter(|url| url.starts_with("data:"))
    }

    /// Whether somebody knows where it is, so that it can go out once more.
    pub const fn may_go_again(&self) -> bool {
        !self.url.is_empty()
    }

    /// The attachment that sends it once more. `address` is the address of a file by its path in the folder of the
    /// chat. `None` when nobody knows where it is.
    pub fn again(&self, address: impl Fn(&str) -> String) -> Option<AttachmentRef> {
        attached_again(self, address)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompactionSummaryPart {
    pub summary: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnErrorPart {
    /// What whoever failed says of it, as [`crate::tool_result::said_of_failure`] has it.
    pub message: String,
    /// What programs call it.
    pub code: String,
    pub cause: Option<FailureCause>,
}

/// The answer was stopped before it was whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoppedPart {
    /// Whether by the user, as its engine said when that happened: it stores only that it was. What was said to an earlier
    /// run is known to [`crate::Snapshot::is_stopped_by_user`].
    pub by_user: bool,
}

/// A part as the timeline keeps it. Tool calls are host-checked cards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartContent {
    Text(TextPart),
    Reasoning(ReasoningPart),
    ToolCall(Box<ToolCallPart>),
    Attachment(AttachmentPart),
    CompactionSummary(CompactionSummaryPart),
    TurnError(TurnErrorPart),
    Stopped(StoppedPart),
    /// The user pressed that the turn before is to go on, and said nothing.
    GoesOn,
}

/// A part as the engine reports it. A tool call is only a claim until the host checks it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartPayload {
    Text(TextPart),
    Reasoning(ReasoningPart),
    ToolCall(Box<ReportedToolCall>),
    Attachment(AttachmentPart),
    CompactionSummary(CompactionSummaryPart),
    TurnError(TurnErrorPart),
    Stopped(StoppedPart),
    GoesOn,
}

impl PartPayload {
    fn into_content(self, trusted: &TrustedBindingSet) -> PartContent {
        match self {
            Self::Text(part) => PartContent::Text(part),
            Self::Reasoning(part) => PartContent::Reasoning(part),
            Self::ToolCall(report) => PartContent::ToolCall(Box::new(ToolCallPart {
                display: ToolDisplaySnapshotV1::from_report(*report, trusted),
            })),
            Self::Attachment(part) => PartContent::Attachment(part),
            Self::CompactionSummary(part) => PartContent::CompactionSummary(part),
            Self::TurnError(part) => PartContent::TurnError(part),
            Self::Stopped(part) => PartContent::Stopped(part),
            Self::GoesOn => PartContent::GoesOn,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelinePart {
    pub id: PartId,
    /// Sequence of the last write of this part, in the timeline's generation.
    pub seq: EventSeq,
    pub content: PartContent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineMessage {
    pub id: MessageId,
    pub role: MessageRole,
    pub turn_id: Option<TurnId>,
    /// Sequence at which the message was first reported, in the timeline's generation.
    pub seq: EventSeq,
    pub facts: MessageFacts,
    /// Sequence of the last write of `facts`.
    facts_seq: EventSeq,
    pub parts: Vec<TimelinePart>,
}

impl TimelineMessage {
    fn new(id: MessageId, role: MessageRole, turn_id: Option<TurnId>, seq: EventSeq) -> Self {
        Self { id, role, turn_id, seq, facts: MessageFacts::default(), facts_seq: seq, parts: Vec::new() }
    }

    /// The files that went along with it.
    fn files(&self) -> impl Iterator<Item = &AttachmentPart> {
        self.parts.iter().filter_map(|part| match &part.content {
            PartContent::Attachment(file) => Some(file),
            _ => None,
        })
    }

    /// Whether the user said it, with files that can go out once more.
    pub fn files_go_again(&self) -> bool {
        self.role == MessageRole::User && self.files().any(AttachmentPart::may_go_again)
    }
}

/// Whether the session runs a turn, as far as the desktop knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutionStatus {
    Idle,
    /// Nothing runs, and the last turn has no end: its engine was gone before it was done.
    CutOff,
    Running {
        turn_id: Option<TurnId>,
    },
    /// A stop was requested; the engine has not reported the turn's end yet.
    Stopping,
    /// The stream is down. `pending_reconcile` while a history snapshot is still needed.
    Disconnected {
        pending_reconcile: bool,
    },
}

impl ExecutionStatus {
    /// Whether nothing runs, however the last turn ended.
    pub(crate) const fn rests(&self) -> bool {
        matches!(self, Self::Idle | Self::CutOff)
    }
}

/// One change reported on the live stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimelineEvent {
    MessageStarted {
        message_id: MessageId,
        role: MessageRole,
        turn_id: Option<TurnId>,
    },
    /// What became known of the message besides its parts.
    MessageFacts {
        message_id: MessageId,
        facts: MessageFacts,
    },
    PartUpserted {
        message_id: MessageId,
        part_id: PartId,
        part: PartPayload,
    },
    TextDelta {
        message_id: MessageId,
        part_id: PartId,
        delta: String,
    },
    PartRemoved {
        message_id: MessageId,
        part_id: PartId,
    },
    MessageRemoved {
        message_id: MessageId,
    },
    ExecutionStarted {
        turn_id: Option<TurnId>,
    },
    /// What the turn that runs is at from now on.
    PhaseChanged {
        phase: TurnPhase,
        since: UtcTimestamp,
    },
    ExecutionIdle,
    ExecutionInterrupted,
    /// The engine ends, and the turn with it before it was done.
    ExecutionCutOff,
    Inbox(InboxEvent),
    /// The chat goes on from before `message_id` with its next prompt, or from its end again.
    CheckpointMoved {
        message_id: Option<MessageId>,
    },
    /// `message_id` and everything after it is gone for good.
    HistoryCut {
        message_id: MessageId,
    },
}

/// A live event with its place in the stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveEvent {
    pub generation: EngineGeneration,
    pub seq: EventSeq,
    pub event: TimelineEvent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryPart {
    pub id: PartId,
    pub payload: PartPayload,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryMessage {
    pub id: MessageId,
    pub role: MessageRole,
    pub turn_id: Option<TurnId>,
    pub facts: MessageFacts,
    pub parts: Vec<HistoryPart>,
}

/// Whether the session ran a turn when the snapshot was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryExecution {
    Idle,
    /// It ran none, and the last one has no end: its engine was gone before it was done.
    CutOff,
    /// It ran none, and whether the last one came to its end could not be read.
    Unread,
    Running {
        turn_id: Option<TurnId>,
    },
}

/// Where a chat goes on from with its next prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryCheckpoint {
    /// From its end: it was not taken back.
    End,
    /// From before this message, which it was taken back to.
    Before(MessageId),
}

/// The engine's history of one session as of `seq` in `generation`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistorySnapshot {
    pub generation: EngineGeneration,
    pub seq: EventSeq,
    pub messages: Vec<HistoryMessage>,
    pub execution: HistoryExecution,
    pub inbox: Vec<QueuedPrompt>,
    /// `None` when it could not be read: whether the chat was taken back is unknown then.
    pub checkpoint: Option<HistoryCheckpoint>,
    /// The agent the user's last prompt went to. `None` when there is none, or the engine does not say.
    pub last_agent: Option<LastAgent>,
    /// The model the session works with, as of that prompt. `None` when there is none, or the engine does
    /// not say.
    pub last_model: Option<LastModel>,
}

impl HistorySnapshot {
    /// What was said in the session, for another program: each message under who said it, `user` or
    /// `assistant`, and what still waits to be sent at the end. `None` when nobody said anything.
    pub fn said(&self, user: &str, assistant: &str) -> Option<String> {
        let delivered = self.messages.iter().map(|message| {
            let texts = message.parts.iter().filter_map(|part| match &part.payload {
                PartPayload::Text(text) => Some(text.text.as_str()),
                _ => None,
            });
            (message.role, texts.collect::<Vec<_>>().join("\n"))
        });
        let waiting = self.inbox.iter().map(|item| (MessageRole::User, item.text.clone()));
        let blocks: Vec<String> = delivered
            .chain(waiting)
            .filter(|(_, text)| !text.trim().is_empty())
            .map(|(role, text)| {
                let name = if role == MessageRole::User { user } else { assistant };
                format!("## {name}\n{}", text.trim())
            })
            .collect();
        (!blocks.is_empty()).then(|| blocks.join("\n\n"))
    }
}

/// What happened to one live event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveOutcome {
    Applied,
    /// Kept until the history snapshot arrives.
    Buffered,
    /// From an older engine generation.
    DroppedStale,
    /// Not newer than what the timeline already has.
    DroppedOutOfOrder,
}

/// What merging a history snapshot did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeReport {
    /// User messages the engine holds, in timeline order: each proves its prompt was admitted.
    pub user_messages: Vec<MessageId>,
    pub applied_buffered: usize,
    pub dropped_buffered: usize,
    /// The buffer overflowed while waiting: events may be missing, so another snapshot is needed.
    pub needs_another_snapshot: bool,
    /// What the chat was at when it was last heard of is over: its turn ended, or it was cut off, which is also what
    /// waited for work in the background. Neither what the user stopped nor a chat first heard of now is news.
    pub has_ended: bool,
}

/// What a window scrolled to in one session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ScrollAnchor {
    /// Keep the newest message in view.
    #[default]
    FollowTail,
    /// Keep this message at this offset from the top of the viewport.
    PinnedMessage { message_id: MessageId, offset_px: i32 },
}

/// One window's view of one session.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ViewportKey {
    pub window: WindowId,
    pub session: SessionId,
}

/// Where a scroll anchor lands in the current timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedAnchor {
    Tail,
    /// Index of the pinned message among the timeline's messages.
    Message {
        index: usize,
        offset_px: i32,
    },
}

/// The timeline of one session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionTimeline {
    session_id: SessionId,
    generation: Option<EngineGeneration>,
    messages: rows::Messages,
    status: ExecutionStatus,
    status_seq: Option<EventSeq>,
    /// The execution status the engine last reported (at `status_seq`), without the local
    /// `Stopping` and `Disconnected` overlays.
    reported_status: ExecutionStatus,
    /// What was said last of where its turn is, and since when.
    phase: Option<(TurnPhase, UtcTimestamp)>,
    /// The highest sequence applied in the current generation, by a live event or a snapshot.
    last_seq: Option<EventSeq>,
    /// Events up to this sequence are covered by a history snapshot.
    floor: Option<EventSeq>,
    /// Removed messages (part `None`) and parts, with the sequence of the removal.
    removed: BTreeMap<(MessageId, Option<PartId>), EventSeq>,
    inbox_seq: BTreeMap<InboxItemId, EventSeq>,
    dock: SessionDock,
    checkpoint: Option<MessageId>,
    checkpoint_seq: Option<EventSeq>,
    awaiting_snapshot: bool,
    /// The user had asked for the end of the turn that ran as the stream broke.
    was_stopping: bool,
    /// The generation a reconnect announced, before its snapshot arrived.
    pending_generation: Option<EngineGeneration>,
    buffer: Vec<LiveEvent>,
    buffer_overflowed: bool,
    /// The last history could not say how the turn stands, and another one was asked for because of that.
    is_execution_unread: bool,
}

impl SessionTimeline {
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            generation: None,
            messages: rows::Messages::default(),
            status: ExecutionStatus::Idle,
            status_seq: None,
            reported_status: ExecutionStatus::Idle,
            phase: None,
            last_seq: None,
            floor: None,
            removed: BTreeMap::new(),
            inbox_seq: BTreeMap::new(),
            dock: SessionDock::default(),
            checkpoint: None,
            checkpoint_seq: None,
            awaiting_snapshot: false,
            was_stopping: false,
            pending_generation: None,
            buffer: Vec::new(),
            buffer_overflowed: false,
            is_execution_unread: false,
        }
    }

    pub const fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    pub const fn generation(&self) -> Option<EngineGeneration> {
        self.generation
    }

    /// The whole history. A page asks for its rows instead ([`Self::rows`]).
    pub fn messages(&self) -> &[TimelineMessage] {
        self.messages.all()
    }

    pub fn message(&self, id: &MessageId) -> Option<&TimelineMessage> {
        self.messages.get(id)
    }

    /// The calls whose connectors show their result in a view of their own, in order, each with when its step ended.
    pub fn viewed_calls(&self) -> impl Iterator<Item = (&str, Option<UtcTimestamp>)> {
        let facts = self.messages().iter().flat_map(|message| &message.parts).filter_map(|part| match &part.content {
            PartContent::ToolCall(step) => Some(&step.display.facts),
            _ => None,
        });
        let calls = facts.flat_map(|facts| {
            facts.connector_calls.iter().flat_map(|calls| calls.iter()).map(|call| (call, facts.time.ended))
        });
        calls.filter(|(call, _)| call.view.is_some()).map(|(call, ended)| (call.call_id.as_str(), ended))
    }

    pub const fn status(&self) -> &ExecutionStatus {
        &self.status
    }

    /// Whether a turn runs that nobody asked to stop yet.
    pub const fn is_running(&self) -> bool {
        matches!(self.status, ExecutionStatus::Running { .. })
    }

    /// What the turn that runs, or is about to, is at and since when. `None` without one, and for a turn nothing
    /// was heard of since the stream is up.
    pub fn phase(&self) -> Option<(&TurnPhase, UtcTimestamp)> {
        let (phase, since) = self.phase.as_ref()?;
        let is_at_it = match self.status {
            ExecutionStatus::Idle | ExecutionStatus::CutOff => *phase == TurnPhase::Admitted,
            ExecutionStatus::Running { .. } | ExecutionStatus::Stopping => true,
            ExecutionStatus::Disconnected { .. } => false,
        };
        is_at_it.then_some((phase, *since))
    }

    /// The message in the queue of the engine that the chat begins with: nothing was said there yet, and nothing runs that
    /// it could wait for.
    pub fn begins_with(&self) -> Option<&QueuedPrompt> {
        let is_new = self.status == ExecutionStatus::Idle && self.from_the_first().next().is_none();
        self.dock.queue().first().filter(|_| is_new)
    }

    /// Whether a turn runs, also one that is being stopped.
    pub const fn is_at_work(&self) -> bool {
        matches!(self.status, ExecutionStatus::Running { .. } | ExecutionStatus::Stopping)
    }

    /// The message the chat was taken back to: its next prompt goes on from before that one.
    pub const fn checkpoint(&self) -> Option<&MessageId> {
        self.checkpoint.as_ref()
    }

    /// The engine said that the chat goes on from its end.
    pub(crate) fn is_at_end(&self) -> bool {
        self.is_checkpoint_known() && self.checkpoint.is_none()
    }

    /// Whether the engine said where the chat goes on from. Until its history is read or it moves nobody knows.
    pub(crate) const fn is_checkpoint_known(&self) -> bool {
        self.checkpoint_seq.is_some()
    }

    /// The message the user said last.
    pub(crate) fn last_said(&self) -> Option<&MessageId> {
        self.messages().iter().rev().find(|message| message.role == MessageRole::User).map(|message| &message.id)
    }

    /// How many messages of the user the next prompt discards. `None` for a chat that was not taken back,
    /// and for one whose history here does not reach back to where it was.
    pub fn discards(&self) -> Option<usize> {
        let from = self.messages.place(self.checkpoint.as_ref()?)?;
        Some(self.messages.since(from).iter().filter(|message| message.role == MessageRole::User).count())
    }

    /// What the user wrote in the message `id` and the review comments that went along with it;
    /// `None` when neither is present, or `id` is not a user message.
    pub(crate) fn written_and_comments_in(
        &self,
        id: &MessageId,
    ) -> Option<(String, Vec<crate::comments::RestoredComment>)> {
        let message = self.message(id).filter(|message| message.role == MessageRole::User)?;
        let texts = message.parts.iter().filter_map(|part| match &part.content {
            PartContent::Text(text) => Some(text.text.as_str()),
            _ => None,
        });
        let joined = texts.collect::<Vec<_>>().join("\n");
        let (said, comments) = crate::comments::said_with_lines(&joined, id);
        (!said.trim().is_empty() || !comments.is_empty()).then(|| (said.to_owned(), comments))
    }

    /// What the user wrote in the message `id`; `None` when that is nothing, or no message of the user.
    pub fn written_in(&self, id: &MessageId) -> Option<String> {
        self.written_and_comments_in(id).map(|(said, _)| said)
    }

    /// The file `part` that went along with the message `id`.
    pub fn attached(&self, id: &MessageId, part: &PartId) -> Option<&AttachmentPart> {
        match &self.message(id)?.parts.iter().find(|known| known.id == *part)?.content {
            PartContent::Attachment(file) => Some(file),
            _ => None,
        }
    }

    /// The files that went along with the message `id`.
    pub fn sent_with(&self, id: &MessageId) -> Vec<&AttachmentPart> {
        self.message(id).into_iter().flat_map(TimelineMessage::files).collect()
    }

    /// The highest sequence applied in the current generation; it never moves back within one.
    pub const fn last_seq(&self) -> Option<EventSeq> {
        self.last_seq
    }

    pub(crate) fn status_mut(&mut self) -> &mut ExecutionStatus {
        &mut self.status
    }

    /// Whether something can wait in the queue of its engine, as far as was heard.
    pub(crate) fn may_wait(&self) -> bool {
        !self.reported_status.rests() || !self.dock.queue().is_empty()
    }

    pub const fn dock(&self) -> &SessionDock {
        &self.dock
    }

    pub(crate) fn dock_mut(&mut self) -> &mut SessionDock {
        &mut self.dock
    }

    pub const fn awaiting_snapshot(&self) -> bool {
        self.awaiting_snapshot
    }

    /// Whether a history of it was read.
    pub(crate) const fn is_read(&self) -> bool {
        self.floor.is_some()
    }

    pub fn buffered(&self) -> usize {
        self.buffer.len()
    }

    /// Whether a turn runs by what the stream said since it is back, while a history is still to come. `None` when it said
    /// nothing yet, or more than is kept.
    pub fn is_heard_running(&self) -> Option<bool> {
        let of_a_turn = |event: &LiveEvent| match event.event {
            TimelineEvent::ExecutionStarted { .. } => Some(true),
            TimelineEvent::ExecutionIdle | TimelineEvent::ExecutionInterrupted | TimelineEvent::ExecutionCutOff => {
                Some(false)
            }
            _ => None,
        };
        let is_heard = !self.buffer.is_empty() && !self.buffer_overflowed;
        // Anything else is of one that began before.
        is_heard.then(|| self.buffer.iter().rev().find_map(of_a_turn).unwrap_or(true))
    }

    /// Where `anchor` lands: a pinned message that left the timeline falls back to the tail.
    pub fn resolve_anchor(&self, anchor: &ScrollAnchor) -> ResolvedAnchor {
        match anchor {
            ScrollAnchor::FollowTail => ResolvedAnchor::Tail,
            ScrollAnchor::PinnedMessage { message_id, offset_px } => self
                .messages
                .place(message_id)
                .map_or(ResolvedAnchor::Tail, |index| ResolvedAnchor::Message { index, offset_px: *offset_px }),
        }
    }

    /// The stream dropped: live events are buffered from now on until a history snapshot.
    pub fn disconnect(&mut self) {
        self.was_stopping |= self.status == ExecutionStatus::Stopping;
        self.status = ExecutionStatus::Disconnected { pending_reconcile: true };
        self.phase = None;
        self.awaiting_snapshot = true;
        self.buffer.clear();
        self.buffer_overflowed = false;
    }

    /// The engine ended while the user was still asked about `calls`. The history the next one tells does not say so.
    pub(crate) fn end_unanswered(&mut self, calls: &BTreeSet<PartId>) {
        let is_one = |part: &TimelinePart| calls.contains(&part.id);
        let messages = self.messages.all().iter().enumerate();
        let places: Vec<usize> =
            messages.filter(|(_, message)| message.parts.iter().any(is_one)).map(|(place, _)| place).collect();
        for place in places {
            self.messages.edit(place, |message| {
                for part in message.parts.iter_mut().filter(|part| is_one(part)) {
                    if let PartContent::ToolCall(call) = &mut part.content {
                        call.display.ends_unanswered();
                    }
                }
            });
        }
    }

    /// The stream is back under `generation`. Events of older generations are dropped; the rest
    /// wait for the history snapshot.
    pub fn reconnect(&mut self, generation: EngineGeneration) {
        if self.generation.is_some_and(|current| generation < current) {
            return;
        }
        if !self.awaiting_snapshot {
            self.disconnect();
        }
        if self.pending_generation.is_none_or(|pending| generation > pending) {
            self.pending_generation = Some(generation);
            self.buffer.retain(|event| event.generation >= generation);
        }
    }

    /// Applies or buffers one live event.
    pub fn apply_live(&mut self, event: LiveEvent, trusted: &TrustedBindingSet) -> LiveOutcome {
        let oldest_accepted = self.pending_generation.max(self.generation);
        if oldest_accepted.is_some_and(|oldest| event.generation < oldest) {
            return LiveOutcome::DroppedStale;
        }
        if !self.awaiting_snapshot && self.generation.is_some_and(|current| event.generation > current) {
            // The engine restarted without a reconnect notice: its sequences start over, so the
            // timeline needs that generation's snapshot before applying anything.
            self.reconnect(event.generation);
        }
        if self.awaiting_snapshot {
            if self.buffer.len() >= MAX_BUFFERED_EVENTS {
                self.buffer_overflowed = true;
                return LiveOutcome::Buffered;
            }
            self.buffer.push(event);
            return LiveOutcome::Buffered;
        }
        if self.generation.is_none() {
            self.generation = Some(event.generation);
        }
        self.apply_now(event, trusted)
    }

    /// Merges a history snapshot. A snapshot older than the timeline's generation is ignored and
    /// reported as `None`. Within the same generation, what live events newer than the snapshot
    /// wrote is kept (sequences never move back); a newer generation replaces the timeline.
    pub fn apply_history(&mut self, snapshot: HistorySnapshot, trusted: &TrustedBindingSet) -> Option<MergeReport> {
        let oldest_accepted = self.pending_generation.max(self.generation);
        if oldest_accepted.is_some_and(|oldest| snapshot.generation < oldest) {
            return None;
        }
        let same_generation = self.generation == Some(snapshot.generation);
        let was_stopping = std::mem::take(&mut self.was_stopping) || self.status == ExecutionStatus::Stopping;
        let before = self.generation.map(|_| self.reported_status.clone());
        let floor = snapshot.seq;
        if !same_generation {
            self.removed.clear();
            self.inbox_seq.clear();
        }
        let previous = self.messages.take();
        for history in snapshot.messages {
            // Removed by a live event newer than the snapshot: not resurrected.
            if removed_after(&self.removed, &history.id, None, floor) {
                continue;
            }
            let mut parts = Vec::with_capacity(history.parts.len());
            for part in history.parts {
                if !removed_after(&self.removed, &history.id, Some(&part.id), floor) {
                    let content = part.payload.into_content(trusted);
                    upsert_part(&mut parts, TimelinePart { id: part.id, seq: floor, content });
                }
            }
            if let Some(place) = self.messages.place(&history.id) {
                self.messages.edit(place, |message| {
                    parts.into_iter().for_each(|part| upsert_part(&mut message.parts, part));
                });
            } else {
                let HistoryMessage { id, role, turn_id, facts, .. } = history;
                self.messages.push(TimelineMessage { facts, parts, ..TimelineMessage::new(id, role, turn_id, floor) });
            }
        }
        for local in previous {
            match self.messages.place(&local.id) {
                Some(place) => {
                    self.messages.edit(place, |message| {
                        let is_answer = message.role == MessageRole::Assistant;
                        for part in local.parts {
                            let is_begun = is_answer && has_words(&part.content);
                            keep_local_part(&mut message.parts, part, is_begun, same_generation, floor);
                        }
                        if same_generation && local.facts_seq > floor {
                            message.facts = std::mem::take(&mut message.facts).then(local.facts);
                            message.facts_seq = local.facts_seq;
                        }
                    });
                }
                None if same_generation && local.seq > floor => {
                    self.messages.push(local);
                }
                None => {}
            }
        }
        self.removed.retain(|_, seq| *seq > floor);

        // A status written by a live event newer than the snapshot stays; only the local
        // disconnected overlay gives way to what the engine last reported.
        let status_is_newer = same_generation && self.status_seq.is_some_and(|last| last > floor);
        let reported = match snapshot.execution {
            HistoryExecution::Idle => Some(ExecutionStatus::Idle),
            HistoryExecution::CutOff => Some(ExecutionStatus::CutOff),
            HistoryExecution::Running { turn_id } => Some(ExecutionStatus::Running { turn_id }),
            HistoryExecution::Unread => None,
        };
        if status_is_newer {
            if matches!(self.status, ExecutionStatus::Disconnected { .. }) {
                self.status = self.reported_status.clone();
            }
        } else if let Some(reported) = reported {
            // A history does not say what its turn is at. What was heard of it still holds.
            let goes_on =
                |phase: &TurnPhase| !reported.rests() || *phase == TurnPhase::Admitted && !snapshot.inbox.is_empty();
            self.phase = self.phase.take().filter(|(phase, _)| same_generation && goes_on(phase));
            self.reported_status = reported.clone();
            self.status = reported;
            self.status_seq = Some(floor);
        } else {
            // What was reported last goes on counting: the history that can say it tells what became of that.
            self.status = ExecutionStatus::Disconnected { pending_reconcile: true };
            (self.status_seq, self.phase) = (None, None);
        }
        let inbox = self.merge_inbox(snapshot.inbox, floor);
        self.dock.reset(inbox);
        if !same_generation || self.checkpoint_seq.is_none_or(|last| last <= floor) {
            match snapshot.checkpoint {
                Some(HistoryCheckpoint::End) => (self.checkpoint, self.checkpoint_seq) = (None, Some(floor)),
                Some(HistoryCheckpoint::Before(id)) => (self.checkpoint, self.checkpoint_seq) = (Some(id), Some(floor)),
                // What was known goes on showing. Whether it is still so nobody knows.
                None => self.checkpoint_seq = None,
            }
        }

        if same_generation {
            self.floor = self.floor.max(Some(floor));
            self.last_seq = self.last_seq.max(Some(floor));
        } else {
            self.floor = Some(floor);
            self.last_seq = Some(floor);
        }
        self.generation = Some(snapshot.generation);
        self.awaiting_snapshot = false;
        self.pending_generation = None;

        let mut report = MergeReport::default();
        let mut buffered = std::mem::take(&mut self.buffer);
        buffered.sort_by_key(|event| event.seq);
        for event in buffered {
            // Events up to the snapshot's sequence are already in it: `apply_now` drops them.
            if event.generation != snapshot.generation {
                report.dropped_buffered += 1;
                continue;
            }
            match self.apply_now(event, trusted) {
                LiveOutcome::Applied => report.applied_buffered += 1,
                LiveOutcome::Buffered | LiveOutcome::DroppedStale | LiveOutcome::DroppedOutOfOrder => {
                    report.dropped_buffered += 1;
                }
            }
        }
        report.user_messages = self
            .messages
            .all()
            .iter()
            .filter(|message| message.role == MessageRole::User)
            .map(|message| message.id.clone())
            .collect();
        report.has_ended = !was_stopping
            && match before {
                Some(ExecutionStatus::Running { .. }) => {
                    matches!(self.reported_status, ExecutionStatus::Idle | ExecutionStatus::CutOff)
                }
                Some(ExecutionStatus::Idle) => self.reported_status == ExecutionStatus::CutOff,
                _ => false,
            };
        // Unless an event that came since says it.
        let is_unread = matches!(self.status, ExecutionStatus::Disconnected { .. });
        if is_unread {
            // One more look is taken at once, and after that one with whatever is heard of the chat next.
            report.needs_another_snapshot = !self.is_execution_unread;
            self.was_stopping = was_stopping;
            self.awaiting_snapshot = true;
        }
        self.is_execution_unread = is_unread;
        if std::mem::take(&mut self.buffer_overflowed) {
            report.needs_another_snapshot = true;
            self.status = ExecutionStatus::Disconnected { pending_reconcile: true };
            self.awaiting_snapshot = true;
        }
        Some(report)
    }

    /// The inbox after a snapshot as of `floor`: the snapshot's items, except that an item a live
    /// event newer than the snapshot wrote keeps what that event said (still queued with its
    /// latest content, or gone), and items queued after the snapshot stay at the end.
    fn merge_inbox(&mut self, inbox: Vec<QueuedPrompt>, floor: EventSeq) -> Vec<QueuedPrompt> {
        self.inbox_seq.retain(|_, seq| *seq > floor);
        let local = self.dock.queue();
        let mut merged: Vec<QueuedPrompt> = Vec::new();
        for item in inbox {
            if merged.iter().any(|kept| kept.id == item.id) {
                continue;
            }
            if self.inbox_seq.contains_key(&item.id) {
                if let Some(newer) = local.iter().find(|queued| queued.id == item.id) {
                    merged.push(newer.clone());
                }
            } else {
                merged.push(item);
            }
        }
        for queued in local {
            if self.inbox_seq.contains_key(&queued.id) && !merged.iter().any(|kept| kept.id == queued.id) {
                merged.push(queued.clone());
            }
        }
        for item in &merged {
            self.inbox_seq.entry(item.id.clone()).or_insert(floor);
        }
        merged
    }

    fn covered(&self, seq: EventSeq) -> bool {
        self.floor.is_some_and(|floor| seq <= floor)
    }

    fn removed_since(&self, message_id: &MessageId, part_id: Option<&PartId>, seq: EventSeq) -> bool {
        let message_gone = self.removed.get(&(message_id.clone(), None)).is_some_and(|removed| *removed >= seq);
        let part_gone = part_id.is_some_and(|part| {
            self.removed.get(&(message_id.clone(), Some(part.clone()))).is_some_and(|removed| *removed >= seq)
        });
        message_gone || part_gone
    }

    fn apply_now(&mut self, event: LiveEvent, trusted: &TrustedBindingSet) -> LiveOutcome {
        let seq = event.seq;
        let outcome = self.write_event(event, trusted);
        if outcome == LiveOutcome::Applied {
            self.last_seq = self.last_seq.max(Some(seq));
        }
        outcome
    }

    fn write_event(&mut self, event: LiveEvent, trusted: &TrustedBindingSet) -> LiveOutcome {
        let seq = event.seq;
        if self.covered(seq) {
            return LiveOutcome::DroppedOutOfOrder;
        }
        match event.event {
            TimelineEvent::MessageStarted { message_id, role, turn_id } => {
                if self.removed_since(&message_id, None, seq) {
                    return LiveOutcome::DroppedOutOfOrder;
                }
                match self.messages.place(&message_id) {
                    Some(place) => {
                        self.messages.edit(place, |message| {
                            message.role = role;
                            if turn_id.is_some() {
                                message.turn_id = turn_id;
                            }
                        });
                    }
                    None => {
                        self.messages.push(TimelineMessage::new(message_id, role, turn_id, seq));
                    }
                }
                LiveOutcome::Applied
            }
            TimelineEvent::MessageFacts { message_id, facts } => {
                let known = self.messages.place(&message_id).and_then(|place| {
                    self.messages.edit(place, |message| {
                        message.facts = std::mem::take(&mut message.facts).then(facts);
                        message.facts_seq = seq;
                    })
                });
                // Nothing is said of a message that is gone.
                known.map_or(LiveOutcome::DroppedOutOfOrder, |()| LiveOutcome::Applied)
            }
            TimelineEvent::PartUpserted { message_id, part_id, part } => {
                if self.removed_since(&message_id, Some(&part_id), seq) {
                    return LiveOutcome::DroppedOutOfOrder;
                }
                self.write_parts(message_id, seq, |parts| {
                    if parts.iter().any(|existing| existing.id == part_id && existing.seq >= seq) {
                        return LiveOutcome::DroppedOutOfOrder;
                    }
                    upsert_part(parts, TimelinePart { id: part_id, seq, content: part.into_content(trusted) });
                    LiveOutcome::Applied
                })
            }
            TimelineEvent::TextDelta { message_id, part_id, delta } => {
                if self.removed_since(&message_id, Some(&part_id), seq) {
                    return LiveOutcome::DroppedOutOfOrder;
                }
                self.write_parts(message_id, seq, |parts| match parts.iter_mut().find(|part| part.id == part_id) {
                    Some(part) if part.seq >= seq => LiveOutcome::DroppedOutOfOrder,
                    Some(part) => match &mut part.content {
                        PartContent::Text(text) => {
                            text.text.push_str(&delta);
                            part.seq = seq;
                            LiveOutcome::Applied
                        }
                        PartContent::Reasoning(reasoning) => {
                            reasoning.summary.push_str(&delta);
                            part.seq = seq;
                            LiveOutcome::Applied
                        }
                        // A delta never turns a card or a file into text.
                        _ => LiveOutcome::DroppedOutOfOrder,
                    },
                    None => {
                        let content = PartContent::Text(TextPart { text: delta });
                        parts.push(TimelinePart { id: part_id, seq, content });
                        LiveOutcome::Applied
                    }
                })
            }
            TimelineEvent::PartRemoved { message_id, part_id } => {
                let is_newer = self.messages.place(&message_id).and_then(|place| {
                    self.messages.edit(place, |message| {
                        let is_newer = message.parts.iter().any(|part| part.id == part_id && part.seq > seq);
                        message.parts.retain(|part| is_newer || part.id != part_id);
                        is_newer
                    })
                });
                if is_newer == Some(true) {
                    return LiveOutcome::DroppedOutOfOrder;
                }
                self.removed.insert((message_id, Some(part_id)), seq);
                LiveOutcome::Applied
            }
            TimelineEvent::MessageRemoved { message_id } => {
                self.messages.remove(&message_id);
                self.removed.insert((message_id, None), seq);
                LiveOutcome::Applied
            }
            TimelineEvent::ExecutionStarted { turn_id } => self.set_status(seq, ExecutionStatus::Running { turn_id }),
            TimelineEvent::PhaseChanged { phase, since } => {
                // A message that waits behind a turn does not change what that one is at.
                let waits = phase == TurnPhase::Admitted && !self.reported_status.rests();
                if waits || self.status_seq.is_some_and(|last| last >= seq) {
                    return LiveOutcome::DroppedOutOfOrder;
                }
                self.phase = Some((phase, since));
                LiveOutcome::Applied
            }
            TimelineEvent::ExecutionIdle | TimelineEvent::ExecutionInterrupted => {
                self.turn_over(seq, ExecutionStatus::Idle)
            }
            TimelineEvent::ExecutionCutOff => self.turn_over(seq, ExecutionStatus::CutOff),
            TimelineEvent::CheckpointMoved { message_id } => self.move_checkpoint(seq, message_id),
            TimelineEvent::HistoryCut { message_id } => {
                let outcome = self.move_checkpoint(seq, None);
                if outcome == LiveOutcome::Applied {
                    let from = self.messages.place(&message_id);
                    let gone = from.map(|from| self.messages.since(from)).unwrap_or_default();
                    let gone: Vec<MessageId> = gone.iter().rev().map(|message| message.id.clone()).collect();
                    for id in gone {
                        self.messages.remove(&id);
                        self.removed.insert((id, None), seq);
                    }
                }
                outcome
            }
            TimelineEvent::Inbox(inbox) => {
                let id = match &inbox {
                    InboxEvent::Enqueued { item } => &item.id,
                    InboxEvent::DeliveryChanged { id, .. }
                    | InboxEvent::Delivered { id }
                    | InboxEvent::Cancelled { id } => id,
                };
                if self.inbox_seq.get(id).is_some_and(|last| *last >= seq) {
                    return LiveOutcome::DroppedOutOfOrder;
                }
                self.inbox_seq.insert(id.clone(), seq);
                self.dock.apply(inbox);
                // Nothing is about to run any more once the last message that waited was taken back.
                if self.reported_status.rests() && self.dock.queue().is_empty() {
                    self.phase = None;
                }
                LiveOutcome::Applied
            }
        }
    }

    fn move_checkpoint(&mut self, seq: EventSeq, to: Option<MessageId>) -> LiveOutcome {
        if self.checkpoint_seq.is_some_and(|last| last >= seq) {
            return LiveOutcome::DroppedOutOfOrder;
        }
        (self.checkpoint, self.checkpoint_seq) = (to, Some(seq));
        LiveOutcome::Applied
    }

    /// The turn does not run any more, which `status` says how.
    fn turn_over(&mut self, seq: EventSeq, status: ExecutionStatus) -> LiveOutcome {
        let outcome = self.set_status(seq, status);
        if outcome == LiveOutcome::Applied {
            self.phase = None;
        }
        outcome
    }

    fn set_status(&mut self, seq: EventSeq, status: ExecutionStatus) -> LiveOutcome {
        if self.status_seq.is_some_and(|last| last >= seq) {
            return LiveOutcome::DroppedOutOfOrder;
        }
        self.status_seq = Some(seq);
        self.reported_status = status.clone();
        self.status = status;
        LiveOutcome::Applied
    }

    /// Has `write` write to the parts of the message `message_id`; a part of an unreported message starts
    /// an assistant message (only the engine's answer streams parts before its message is announced).
    fn write_parts(
        &mut self,
        message_id: MessageId,
        seq: EventSeq,
        write: impl FnOnce(&mut Vec<TimelinePart>) -> LiveOutcome,
    ) -> LiveOutcome {
        let place = match self.messages.place(&message_id) {
            Some(place) => place,
            None => self.messages.push(TimelineMessage::new(message_id, MessageRole::Assistant, None, seq)),
        };
        // The message was found or put there just now.
        self.messages.edit(place, |message| write(&mut message.parts)).unwrap_or(LiveOutcome::DroppedOutOfOrder)
    }
}

/// True when a live event newer than the snapshot as of `floor` removed this message (`part`
/// `None`) or part.
fn removed_after(
    removed: &BTreeMap<(MessageId, Option<PartId>), EventSeq>,
    message: &MessageId,
    part: Option<&PartId>,
    floor: EventSeq,
) -> bool {
    removed.get(&(message.clone(), part.cloned())).is_some_and(|seq| *seq > floor)
}

/// Writes `part` by id. A tool card keeps the provenance of its first snapshot (ADR-041 §4).
fn upsert_part(parts: &mut Vec<TimelinePart>, part: TimelinePart) {
    match parts.iter_mut().find(|existing| existing.id == part.id) {
        Some(existing) => {
            if let (PartContent::ToolCall(first), PartContent::ToolCall(later)) = (&mut existing.content, &part.content)
            {
                first.display.merge_update(later.display.clone());
                existing.seq = part.seq;
                return;
            }
            let part = match (&existing.content, part) {
                (PartContent::Reasoning(before), mut part) => {
                    if let PartContent::Reasoning(later) = &mut part.content {
                        later.time = before.time.then(later.time);
                    }
                    part
                }
                (PartContent::Stopped(before), mut part) => {
                    if let PartContent::Stopped(later) = &mut part.content {
                        later.by_user |= before.by_user;
                    }
                    part
                }
                (_, part) => part,
            };
            *existing = part;
        }
        None => parts.push(part),
    }
}

/// Whether something was written of the text `content` is.
fn has_words(content: &PartContent) -> bool {
    match content {
        PartContent::Text(part) => !part.text.trim().is_empty(),
        PartContent::Reasoning(part) => !part.summary.trim().is_empty(),
        _ => false,
    }
}

/// A part the timeline had before a snapshot. Newer than the snapshot in the same generation, it
/// wins; otherwise the snapshot's version stays, except that a tool card keeps its first provenance.
/// The engine stores nothing of a text of an answer before it is whole, so what `is_begun` of one it
/// ended in is known here only, and stays.
fn keep_local_part(
    parts: &mut Vec<TimelinePart>,
    local: TimelinePart,
    is_begun: bool,
    same_generation: bool,
    floor: EventSeq,
) {
    let newer = same_generation && local.seq > floor;
    match parts.iter_mut().find(|part| part.id == local.id) {
        Some(snapshot) => match (&mut snapshot.content, local.content) {
            (PartContent::ToolCall(from_snapshot), PartContent::ToolCall(mut first)) => {
                if !newer {
                    first.display.merge_update(from_snapshot.display.clone());
                }
                from_snapshot.display = first.display;
                if newer {
                    snapshot.seq = local.seq;
                }
            }
            (slot, content) if newer => {
                *slot = content;
                snapshot.seq = local.seq;
            }
            (PartContent::Stopped(now), PartContent::Stopped(before)) => now.by_user |= before.by_user,
            (slot, content) if is_begun && !has_words(slot) => *slot = content,
            _ => {}
        },
        None if newer => parts.push(local),
        None if is_begun => parts.push(TimelinePart { seq: floor, ..local }),
        None => {}
    }
}
