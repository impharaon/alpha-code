//! Session domain: drafts, prompt admission and message projection (writers
//! `message-projection`, `media-attachment-prefetch`). Design §4.2, §4.3.
//!
//! A submission is sent once. An ambiguous outcome is reconciled read-only by the
//! pre-minted message id and is never resent automatically (S2).
#![forbid(unsafe_code)]

mod asked;
mod attended;
mod called;
pub mod chats;
pub mod comments;
pub mod composer;
pub mod dock;
pub mod elicitation;
pub mod engine_control;
pub mod helpers;
mod left_by_another;
pub mod made_picture;
pub mod media_prefetch;
pub mod on_its_way;
pub mod outgoing;
pub mod projects;
pub mod prompt;
pub mod readers;
pub mod record;
pub mod recovery;
pub mod service;
mod stopped;
pub mod timeline;
pub mod tool_display;
pub mod tool_result;
mod turns;
pub mod unsent;

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{
    CanonicalDirectory, ElicitationRequestId, EngineGeneration, IdError, InboxItemId, MessageId, PartId, SessionId,
    WindowId, WorkspaceId,
};
use codepuppy_contracts::models::{EngineModelRef, ModelKey, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::TimestampedIdMint;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{
    AmbiguousSendCause, DefiniteSendError, ElicitationPrompt, ElicitationResolution, PromptAdmission,
    PromptPartSnapshotV1, PromptSubmissionSnapshot,
};
use serde::{Deserialize, Serialize};

pub use asked::{ModelChoice, Question};
pub use attended::{ChatLeft, ChatNews, ChatWaits, NewsOfChat};
pub use called::{Called, CalledOf};
pub use chats::{ChatEntry, KnownChat, ListedChat};
pub use comments::{CommentWriting, ReviewComment, said};
pub use composer::{CallKind, CameSince, Looked, MadeKind, SentCommand, SlashCall, slash_call};
pub use dock::{CancelQueuedRequest, DockEffect, DockRefusal, InboxEvent, QueuedPrompt, SendNow, SessionDock};
pub use elicitation::{Elicitation, ElicitationEdit, ElicitationReply, ElicitationState, ElicitationVerdict};
pub use engine_control::{ControlFailure, EngineControl, EngineControlPort, controls_of};
pub use helpers::Helper;
use left_by_another::Whose;
pub use left_by_another::{LookUp, LookedUp, SignedIn, TakenOut, ToTakeOut, WaitsThere, take_out};
pub use made_picture::{MadePicture, NotSaved, PictureNow, PictureOutcome, PictureRefusal, Since};
pub use media_prefetch::{
    AttachmentClass, MAX_ATTACHMENT_BYTES, MediaKind, MediaPrefetchCoordinator, PrefetchEffect, PrefetchKey,
    TranscriptBinding, TranscriptPrefetchState, classify_attachment,
};
pub use on_its_way::{OnItsWay, OnItsWayPlace, send_what_did_not_arrive};
pub use outgoing::{
    ActiveStep, EnginePresence, Engines, LeavingStep, LiveEngine, MAX_BACKOFF_MS, OutgoingPlace, OutgoingRecord,
    OutgoingStep, OutgoingWish, OutgoingWorld, QueuedProbe, UnknownFence, backoff_ms, plan_outgoing_steps,
};
pub use projects::{ChatAge, ChatDay, ChatListing, ListedProject, ProjectChat, ProjectEntry, Projects};
pub use prompt::{FileVersion, PromptInput, PromptOrigin, prepare_submission};
pub use readers::{FileReaders, ReaderStates};
pub use recovery::{PromptRecoveryAction, ambiguous_recovery, definite_recovery};
pub use service::{
    FileRefusal, HeldBack, PreparedPrompt, PromptReceipt, RefusedFile, SessionService, SubmitOutcome, probe_outgoing,
    probe_submission, send_prepared,
};
pub use timeline::{
    ExecutionStatus, HistorySnapshot, LiveEvent, LiveOutcome, MergeReport, ScrollAnchor, SessionTimeline, ViewportKey,
};
pub use tool_display::{OwnTools, ToolDisplaySnapshotV1, TrustedBindingSet, TrustedToolBinding, TrustedToolBindings};
pub use turns::SendWaits;
pub use unsent::UnsentTexts;
pub use unsent::beside::SetAside;

/// Draft key: one draft per window, workspace and session (`None` = a new session), so windows
/// never overwrite or clear each other's drafts.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftKey {
    pub window: WindowId,
    pub workspace: WorkspaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
}

/// A file attached to a draft, by reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRef {
    pub mime: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
}

/// Editable content of one draft. The default value is "no draft".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentRef>,
    /// The agent the user picked. A tier with an agent of its own goes before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The message that agent was picked for, which is on its way or came back. `None` when it was picked for this draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent_of: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<EngineModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<ReasoningVariantId>,
    /// What was picked from the list for the text, the last pick at the end. It goes along where the text says it,
    /// so what the user takes out and brings back goes along again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<composer::Mention>,
    /// What its files are, by their addresses: of a draft as they were attached or as it was sent last, of a message as
    /// they were at the press. One of which nothing is known goes out as it is.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub revisions: BTreeMap<String, FileVersion>,
    /// What the system said at the press of the files its text names. They go out as they are by then, so this holds nothing
    /// back: it only says afterwards whether one is still what was sent.
    #[serde(skip)]
    pub(crate) named: BTreeMap<String, FileVersion>,
    /// The message it is, which came back and which the user changed nothing of since: pressed again it is that one and
    /// not another. Neither its words nor those of another draft say so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) made_of: Option<MessageId>,
    /// The messages in it of which an engine said only the words, while what was kept of them here could not be read. Once it
    /// can be, their files come along ([`Self::files_come`]), whatever the user wrote since. One that was sent or emptied waits
    /// for none.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) awaits_files_of: BTreeSet<MessageId>,
}

impl Draft {
    /// Whether there is nothing in it that the user wrote or chose.
    pub fn is_blank(&self) -> bool {
        let Self { text, attachments, agent, model, variant, .. } = self;
        let is_empty = text.is_empty() && attachments.is_empty() && !self.is_unseen();
        is_empty && agent.is_none() && model.is_none() && variant.is_none()
    }

    /// Whether something is written in it or attached to it: a file alone is as much of a message as words are.
    pub fn says_something(&self) -> bool {
        !self.text.trim().is_empty() || !self.attachments.is_empty()
    }

    /// Whether it is a message that came back and of which nobody could say yet what is in it. The user sees nothing of it,
    /// and it is there all the same.
    pub(crate) fn is_unseen(&self) -> bool {
        self.made_of.is_some() && !self.awaits_files_of.is_empty() && !self.says_something()
    }

    /// Whether it only says that the last turn is to go on, which the user pressed and did not write.
    pub fn only_goes_on(&self) -> bool {
        let mentions = composer::mentioned_in(&self.text, &self.mentions);
        mentions.iter().any(|(_, mention)| mention.of == composer::Mentioned::GoesOn)
    }

    /// The user picked `agent` for it, or none.
    pub(crate) fn works_as(&mut self, agent: Option<String>) {
        (self.agent, self.agent_of) = (agent, None);
    }

    /// The messages `is_gone` names are none any more, and with one of them goes the agent that was picked for it.
    pub(crate) fn loses_agent_of(&mut self, is_gone: impl Fn(&MessageId) -> bool) {
        if self.agent_of.as_ref().is_some_and(is_gone) {
            self.works_as(None);
        }
    }

    /// `mention` was picked.
    pub(crate) fn mention(&mut self, mention: composer::Mention) {
        self.mentions.retain(|known| *known != mention);
        self.mentions.push(mention);
    }

    /// What was written before goes before what is here. The two are another message than either was.
    pub(crate) fn put_before(&mut self, before: Self) {
        let Self { text, attachments, mentions, revisions, awaits_files_of, .. } = before;
        (self.text, self.made_of) = (on_its_way::joined(&text, &self.text), None);
        mentions.into_iter().for_each(|mention| self.mention(mention));
        self.attached_before(attachments, revisions);
        self.awaits_files_of.extend(awaits_files_of);
    }

    /// `attachments` were attached before those here, which `revisions` says something of. What is known of one here counts.
    fn attached_before(&mut self, mut attachments: Vec<AttachmentRef>, revisions: BTreeMap<String, FileVersion>) {
        self.attachments.retain(|file| !attachments.iter().any(|before| before.url == file.url));
        attachments.append(&mut self.attachments);
        self.attachments = attachments;
        for (url, version) in revisions {
            self.revisions.entry(url).or_insert(version);
        }
        self.prune_revisions();
    }

    /// The message `id` is known by now as it was `sent`. If this waits for its files they are here from now on, and what was
    /// picked for its words is where these are there still. All the user wrote, attached and chose since stays as it is.
    pub(crate) fn files_come(&mut self, id: &MessageId, sent: &Self) {
        let Self { attachments, mentions, revisions, .. } = sent;
        if !self.awaits_files_of.remove(id) || attachments.is_empty() && mentions.is_empty() {
            return;
        }
        // Of two by one name the one that was picked since counts.
        let mut picked: Vec<_> = mentions.iter().filter(|mention| !self.mentions.contains(mention)).cloned().collect();
        picked.append(&mut self.mentions);
        // With more in it this is another message than one that came back.
        (self.mentions, self.made_of) = (picked, None);
        self.attached_before(attachments.clone(), revisions.clone());
    }

    /// What was written `later` goes behind what is here, with everything it takes along. What was chosen for it counts.
    pub(crate) fn goes_on_with(&mut self, later: Self) {
        self.text = on_its_way::joined(&self.text, &later.text);
        for file in later.attachments {
            if !self.attachments.iter().any(|kept| kept.url == file.url) {
                self.attachments.push(file);
            }
        }
        self.revisions.extend(later.revisions);
        self.prune_revisions();
        self.awaits_files_of.extend(later.awaits_files_of);
        later.mentions.into_iter().for_each(|mention| self.mention(mention));
        if later.agent.is_some() {
            (self.agent, self.agent_of) = (later.agent, later.agent_of);
        }
        if later.model.is_some() {
            (self.model, self.variant) = (later.model, later.variant);
        }
    }

    /// What was in its files is known now, as far as those are the ones it has. `parts` are what goes out of it: what was
    /// said in a clip before does not go along with one that is another by now.
    fn files_read(&mut self, parts: &mut Vec<PromptPartSnapshotV1>, files: &BTreeMap<String, FileVersion>) {
        for (url, known) in &mut self.revisions {
            if let Some(read) = files.get(url).filter(|read| read.told == known.told) {
                if !known.may_be_still(*read) {
                    service::transcript_of(parts, url).map(|at| parts.remove(at));
                }
                *known = *read;
            }
        }
    }

    /// Drops content revisions of attachments no longer in the draft.
    pub(crate) fn prune_revisions(&mut self) {
        self.revisions.retain(|url, _| self.attachments.iter().any(|file| &file.url == url));
    }

    /// The attachments as submission file parts, in draft order.
    pub fn parts(&self) -> Vec<PromptPartSnapshotV1> {
        self.attachments
            .iter()
            .map(|attachment| PromptPartSnapshotV1::File {
                mime: attachment.mime.clone(),
                url: attachment.url.clone(),
                filename: attachment.filename.clone(),
            })
            .collect()
    }
}

/// Where a submission that is not (yet) admitted stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmissionState {
    /// It is on its way: the engine has not answered yet.
    Sending,
    /// The engine definitely refused it.
    Rejected { error: DefiniteSendError },
    /// The outcome is unknown; it is reconciled by message id, never resent automatically.
    Unconfirmed { cause: AmbiguousSendCause },
}

/// A submission not admitted (yet), with the draft content it was sent from. While it is on its way that is in no
/// draft; when it did not arrive, as far as anybody knows, it is in the one of its chat again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmissionRecord {
    pub key: DraftKey,
    pub submission: PromptSubmissionSnapshot,
    /// The draft at send time.
    pub confirmed: Draft,
    pub state: SubmissionState,
    /// How sending this very message ended before, when nobody knows that yet.
    pub unconfirmed: Option<AmbiguousSendCause>,
    /// The press this attempt is of.
    pub(crate) pressed: Press,
    pub(crate) whose: Whose,
    /// When this submission attempt was sent.
    pub(crate) seq: HandOver,
    /// What an earlier attempt of this same id was sent as that nobody heard of, the one in the widest tier: what the
    /// engine has is no less than that, whatever becomes of a later attempt, until it is known.
    pub(crate) sent_before: Option<PromptSubmissionSnapshot>,
    /// When the last of those attempts was sent.
    pub(crate) sent_before_seq: Option<HandOver>,
    /// The comments on lines that went along.
    pub(crate) comments: comments::Claim,
    /// The messages that came back whose words it repeats.
    pub(crate) repeats: Vec<on_its_way::Repeated>,
    /// Those of them nobody knew the outcome of as it was sent.
    pub(crate) unclear: Vec<on_its_way::Unclear>,
    /// It was made of an old message, whose edit is over once the engine has it.
    pub(crate) ends_edit: bool,
    /// The user stopped it while it was on its way.
    pub is_stopped: bool,
}

impl SubmissionRecord {
    /// What went out last was not taken: it is again what was sent before that, if anything was.
    pub(crate) fn forget_last_attempt(&mut self) -> bool {
        let Some(previous) = self.sent_before.take() else { return false };
        self.submission = previous;
        self.seq = self.sent_before_seq.take().unwrap_or_else(|| self.seq.clone());
        true
    }

    /// Whether it may have arrived and nobody here knows. Of one that was refused the attempt before may, when nobody
    /// heard of that.
    pub(crate) fn is_unknown(&self) -> bool {
        match self.state {
            SubmissionState::Sending => false,
            SubmissionState::Rejected { .. } => self.unconfirmed.is_some(),
            SubmissionState::Unconfirmed { .. } => true,
        }
    }

    pub const fn recovery(&self) -> PromptRecoveryAction {
        match self.state {
            // Like an unknown outcome it is only ever looked up by its message id, never sent again.
            SubmissionState::Sending => PromptRecoveryAction::ReconcileByMessageId,
            SubmissionState::Rejected { error } => definite_recovery(error),
            SubmissionState::Unconfirmed { cause } => ambiguous_recovery(cause),
        }
    }

    /// The tier this message runs in if the engine has it. An attempt before under the same id may have arrived: that
    /// one comes first until it is known.
    pub(crate) fn went_out_in(&self) -> Option<PermissionTier> {
        tier_of_submission(self.sent_before.as_ref().unwrap_or(&self.submission))
    }
}

/// Ordering of permission tiers from narrowest to widest (`ReadOnly < Ask < Auto < FullUnsandboxed`).
const fn tier_rank(tier: PermissionTier) -> u8 {
    match tier {
        PermissionTier::ReadOnly => 0,
        PermissionTier::Ask => 1,
        PermissionTier::Auto => 2,
        PermissionTier::FullUnsandboxed => 3,
    }
}

/// The permission tier `submission` names or implies for the engine.
pub(crate) fn tier_of_submission(submission: &PromptSubmissionSnapshot) -> Option<PermissionTier> {
    submission.tier.or_else(|| submission.agent.as_deref().map(|agent| PermissionTier::from_agent_name(Some(agent))))
}

/// Whether `one` was sent in a wider tier than `other`.
pub(crate) fn is_wider(one: &PromptSubmissionSnapshot, other: &PromptSubmissionSnapshot) -> bool {
    let rank = |sent: &PromptSubmissionSnapshot| tier_of_submission(sent).map(tier_rank);
    rank(one) > rank(other)
}

/// Which press of send it was: the higher, the later. They are counted in the document that has the messages on their
/// way ([`unsent::UnsentTexts::next_press`]) and on from there in the next run, so neither an id nor a clock says which
/// one came later. The default is that of a message nobody here knows the press of, and before all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Press(u64);

impl Press {
    pub(crate) fn is_known(self) -> bool {
        self > Self::default()
    }

    /// It was after the press `last` of the runs before.
    pub(crate) fn goes_on_from(&mut self, last: Self) {
        self.0 += if self.is_known() { last.0 } else { 0 };
    }
}

/// When something went to an engine, in the order of that: by the count of this run or, in an earlier one, which is
/// before all of it, by the press it was of. The default is before everything.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct HandOver {
    count: u64,
    earlier: Option<Press>,
}

impl HandOver {
    /// It was in an earlier run, with the press `pressed`.
    pub(crate) const fn earlier(pressed: Press) -> Self {
        Self { count: 0, earlier: Some(pressed) }
    }
}

/// A tier an engine was asked to put a chat in as it sent a waiting message now or summed up. It may have done so until
/// it says otherwise or a later tier is confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TierAsked {
    pub(crate) key: DraftKey,
    pub(crate) session: SessionId,
    /// The message that was to be sent now, if it was that.
    pub(crate) item: Option<InboxItemId>,
    pub(crate) tier: PermissionTier,
    pub(crate) seq: HandOver,
    /// Its answer was lost.
    pub(crate) is_lost: bool,
}

/// A message that is a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommandSent {
    pub(crate) chat: SessionId,
    pub(crate) pressed: Press,
    pub(crate) sent: SentCommand,
    /// It was written down to go out, so an engine may be at it. Before that its chat was only looked at.
    pub(crate) may_run: bool,
    /// An engine was asked for it since and had nothing it left. What is found there later can be of it still.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) is_not_found: bool,
    /// What the user sent, from when an engine has it until nothing waits in its chat: what waits there does not say it.
    /// It is nowhere else, so it stays until that is known, whoever is signed in by then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) said: Option<Box<unsent::PersistedOutgoing>>,
    /// The names an engine gave to what it left in the queue, as far as they were asked for.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) made: BTreeSet<MessageId>,
    /// Those of its chat that the user wrote the same way, letter by letter.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) alike: BTreeSet<MessageId>,
}

impl CommandSent {
    /// Nothing of it waits anywhere any more.
    pub(crate) fn is_over(&mut self) {
        self.said = None;
    }

    /// Whether an engine may be at it, as far as one could say.
    pub(crate) const fn may_be_at_work(&self) -> bool {
        self.may_run && !self.is_not_found
    }
}

/// The last message of a chat the engine got, or that is no message any more, and the tier the user sent it in, or one
/// before it that said so.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LastPress {
    pub(crate) message: MessageId,
    pub(crate) pressed: Press,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tier: Option<PermissionTier>,
    /// The user chose that tier, and nobody heard an engine say that it got it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) is_unheard: bool,
}

impl LastPress {
    pub(crate) const fn new(message: MessageId, pressed: Press, tier: Option<PermissionTier>) -> Self {
        Self { message, pressed, tier, is_unheard: false }
    }
}

/// The agent a session works with since one of its user messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastAgent {
    pub message_id: MessageId,
    /// `None` is the engine's own agent: no message of the session named one yet.
    pub agent: Option<String>,
}

/// The model a session works with since one of its user messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastModel {
    pub message_id: MessageId,
    pub model: EngineModelRef,
    pub variant: Option<ReasoningVariantId>,
}

/// What a chat goes on with that got a message which was set aside. The tier, the model and the agent that one goes out
/// with are its own: sending it chooses nothing for what is written next, in no window and no later run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct GoesOn {
    pub(crate) tier: PermissionTier,
    pub(crate) agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<EngineModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) variant: Option<ReasoningVariantId>,
}

/// The model the user picked for one draft or session, with the reasoning variant asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelPick {
    pub model: ModelKey,
    pub variant: Option<ReasoningVariantId>,
}

/// A new chat whose first prompt was admitted: what was in `slot` is `session`'s by now, and a window that
/// still shows the slot goes along.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartedChat {
    pub slot: DraftKey,
    pub session: SessionId,
}

/// Where a pending go-back (`Revert`) or undo (`Unrevert`) request stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MovingPhase {
    /// Request is currently in flight to the engine.
    InFlight,
    /// Engine answered `Busy`; waiting for the engine's turn-ended event (never on a timer).
    WaitingForTurnEnd,
    /// Answer was lost (`Unconfirmed`); waiting for a chat history read to see whether it took effect. One that does
    /// not say it is read once more.
    ReconcilingUnconfirmed { is_read_again: bool },
}

/// A chat that goes back to one of its messages, or to its end again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovingChat {
    /// The draft of the window that asked for it.
    pub key: DraftKey,
    /// Target message id for a `Revert` wish (`None` for `Unrevert`).
    pub(crate) message: Option<MessageId>,
    /// What takes the place of that draft once the engine did it, which is what the message said and took along, and
    /// the draft it is meant to take the place of. `None` leaves the draft.
    pub edited: Option<(Draft, Draft)>,
    /// Review comments restored from the edited message.
    pub(crate) edited_comments: Vec<comments::RestoredComment>,
    /// Review comments that were over the composer when the edit was requested.
    pub(crate) before_comments: Vec<ReviewComment>,
    /// Current phase of the go-back / undo wish.
    pub(crate) phase: MovingPhase,
    /// What the user had said last and what the chat was taken back to as the wish was made.
    pub(crate) since: (Option<MessageId>, Option<MessageId>),
    /// Engine generation of the timeline when the wish was created.
    pub(crate) generation: Option<EngineGeneration>,
    /// The user wrote on since: it is not asked for again.
    pub(crate) is_overtaken: bool,
    /// Number of retries already sent for this wish (at most 1 total across `Busy` and `Unconfirmed`).
    pub(crate) retries: u8,
}

impl MovingChat {
    /// Whether its request is at the engine. Until it comes back nothing takes its place.
    pub fn is_asked(&self) -> bool {
        self.phase == MovingPhase::InFlight
    }

    /// Whether it waits for the turn of its chat to end.
    pub fn waits_for_turn_end(&self) -> bool {
        self.phase == MovingPhase::WaitingForTurnEnd
    }
}

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub drafts: BTreeMap<DraftKey, Draft>,
    /// What was written on lines of the changes and goes along with the next message, by the draft of that.
    comments: BTreeMap<DraftKey, Vec<ReviewComment>>,
    /// The comment each window writes.
    writing: BTreeMap<WindowId, CommentWriting>,
    /// Every draft and every message on its way, as they outlive the application ([`SessionService::keep_drafts`]).
    pub unsent: UnsentTexts,
    /// The drafts whose place the text of an old message took.
    aside: BTreeMap<DraftKey, unsent::Aside>,
    /// One record per outgoing message from press until it ends (`Delivered`, back in draft, or dropped).
    pub outgoing: BTreeMap<MessageId, OutgoingRecord>,
    /// What is known of the engines the messages went to.
    pub engines: Engines,
    /// Submissions not admitted (on their way, refused or unconfirmed), keyed by message id.
    pub submissions: BTreeMap<MessageId, SubmissionRecord>,
    /// The last submission prepared for each draft; a message that came back is sent again under its own id.
    pub latest: BTreeMap<DraftKey, MessageId>,
    /// Admitted messages per session, each recorded once, in admission order.
    pub admitted: BTreeMap<SessionId, Vec<MessageId>>,
    /// What the files of those were as they were sent, by their addresses.
    pub(crate) sent_files: BTreeMap<MessageId, BTreeMap<String, FileVersion>>,
    /// The messages that are commands, by their ids here. Nothing else says that one is a command, and it is known
    /// before the first one goes out. The engine makes messages of its own of them.
    commands: BTreeMap<MessageId, CommandSent>,
    /// The messages that went out from beside the composer, with what their chat goes on with. Of every other one that is
    /// what it went out with itself.
    pub(crate) goes_on: BTreeMap<MessageId, GoesOn>,
    /// Monotonic counter ordering sends and confirmed tier switches.
    tier_seq: u64,
    /// The last press whose tier each chat got, in whatever tier the engine is since.
    last_press: BTreeMap<SessionId, LastPress>,
    /// When the latest confirmed tier of each session went there (admitted tier-naming prompt, confirmed `SendNow`, or
    /// confirmed `Compact`). Unanswered sends at or before that are superseded.
    confirmed_tier_seq: BTreeMap<SessionId, HandOver>,
    /// The tiers engines were asked for otherwise than with a message, in the order of that.
    tiers_asked: Vec<TierAsked>,
    /// What begins a turn without a message of its own and the engine has not answered yet, in the order of the presses.
    turns: Vec<turns::TurnAsked>,
    /// What was pressed of the extensions and is not on record yet, each with the last press of send before it.
    changes: BTreeMap<u64, Press>,
    /// The tier chosen for the next prompt of a chat, until that prompt was admitted.
    pub chosen_tiers: BTreeMap<DraftKey, PermissionTier>,
    /// The agent each session goes on with, by the last user message this host sent there or found in its
    /// history, and the last press there by then. A session is absent while nothing is known of it.
    pub(crate) last_agents: BTreeMap<SessionId, (Press, LastAgent)>,
    /// The model picked for the next prompt of a chat, until that prompt was admitted.
    pub picked_models: BTreeMap<DraftKey, ModelPick>,
    /// The model each session goes on with, by the last user message this host sent there or found in its
    /// history, and the last press there by then. A session is absent while nothing is known of it.
    pub(crate) last_models: BTreeMap<SessionId, (Press, LastModel)>,
    /// The projected timeline of each session the engine reported.
    pub timelines: BTreeMap<SessionId, SessionTimeline>,
    /// Where each window scrolled in each session; absent means following the tail.
    pub viewports: BTreeMap<ViewportKey, ScrollAnchor>,
    /// Audio and video transcripts, by content address (#233).
    pub media: MediaPrefetchCoordinator,
    /// The chats this host sent to or opened, whichever window did, and those the engine keeps.
    pub chats: BTreeMap<SessionId, KnownChat>,
    /// Those that began with a message this host sent: whoever listens to the engine heard all of them.
    pub(crate) begun: BTreeSet<SessionId>,
    /// Chats that were here and are not any more. One that comes back is not among them.
    pub gone: BTreeSet<SessionId>,
    /// The sessions that work for another one, by whom they are.
    helpers: BTreeMap<SessionId, Helper>,
    /// The projects those chats stand in.
    pub projects: Projects,
    /// The questions that wait for the user, oldest first, and those that waited too long.
    pub elicitations: BTreeMap<ElicitationRequestId, Elicitation>,
    /// The chats the engine is being asked to take back or forward again.
    pub moving: BTreeMap<SessionId, MovingChat>,
}

impl Snapshot {
    pub fn latest_submission(&self, key: &DraftKey) -> Option<&SubmissionRecord> {
        self.latest.get(key).and_then(|message_id| self.submissions.get(message_id))
    }

    /// The session of the chat `key`: a new one has it once its first message is on its way.
    pub fn session_of(&self, key: &DraftKey) -> Option<SessionId> {
        key.session.clone().or_else(|| self.latest_submission(key)?.submission.session_id.clone())
    }

    /// The message that is on its way to `session` for what it calls. The engine answers one when that is done,
    /// which may take long and wait for the user; until then its chat is at work.
    pub fn call_in(&self, session: &SessionId) -> Option<&SubmissionRecord> {
        self.submissions.values().find(|record| {
            record.state == SubmissionState::Sending
                && record.submission.session_id.as_ref() == Some(session)
                && slash_call(&record.submission.text).is_some()
        })
    }

    /// What goes on in the chat `key`. What a message of it calls is at work before the engine says anything of a turn; what
    /// was written since goes out after it. That a turn was cut off is said nowhere in a chat that was taken back: that says
    /// itself how it goes on.
    pub fn execution(&self, key: &DraftKey) -> ExecutionStatus {
        let timeline = key.session.as_ref().and_then(|session| self.timeline(session));
        let status = timeline.map_or(ExecutionStatus::Idle, |timeline| match timeline.status() {
            ExecutionStatus::CutOff if timeline.checkpoint().is_some() => ExecutionStatus::Idle,
            status => status.clone(),
        });
        if matches!(status, ExecutionStatus::Running { .. } | ExecutionStatus::Stopping) {
            return status;
        }
        match self.session_of(key).and_then(|session| self.call_in(&session)) {
            Some(call) if call.is_stopped => ExecutionStatus::Stopping,
            Some(_) => ExecutionStatus::Running { turn_id: None },
            None => status,
        }
    }

    /// Submissions that ended without a known outcome.
    pub fn unsettled(&self) -> impl Iterator<Item = &SubmissionRecord> {
        self.submissions.values().filter(|record| matches!(record.state, SubmissionState::Unconfirmed { .. }))
    }

    pub fn is_admitted(&self, message_id: &MessageId) -> bool {
        self.admitted_in(message_id).is_some()
    }

    /// Whether `item` in `session` remains in a retiring engine fence (either because it entered without a
    /// local submission record, or because a withdrawal attempt failed and is still being retried).
    pub fn stays_in_old_fence(&self, session: &SessionId, item: &InboxItemId) -> bool {
        let Some(timeline) = self.timelines.get(session) else { return false };
        let Some(generation) = timeline.generation().filter(|g| self.engines.is_revoked(*g)) else {
            return false;
        };
        if !timeline.dock().queue().iter().any(|q| &q.id == item) {
            return false;
        }
        let Ok(id) = MessageId::new(item.as_str()) else { return true };
        match self.outgoing.get(&id) {
            None => !self.submissions.contains_key(&id),
            Some(rec) => {
                rec.failures > 0
                    && matches!(
                        rec.place,
                        OutgoingPlace::Leaving { engine, step: LeavingStep::Withdraw } if engine == generation
                    )
            }
        }
    }

    /// The session that admitted `message_id`.
    pub fn admitted_in(&self, message_id: &MessageId) -> Option<&SessionId> {
        self.admitted.iter().find(|(_, messages)| messages.contains(message_id)).map(|(session, _)| session)
    }

    /// The files that went out with the admitted `message` by their addresses, each as it was then. `None` where nobody
    /// knows.
    pub fn files_sent(&self, message: &MessageId) -> Option<&BTreeMap<String, FileVersion>> {
        self.sent_files.get(message)
    }

    /// The message the user sent from here that `message` of `session` is: itself, or the command the engine made
    /// it of. That is the last one that went out while the chat did not have it. `None` for one that was not sent
    /// from here.
    pub fn sent_as<'a>(&'a self, session: &SessionId, message: &'a MessageId) -> Option<&'a MessageId> {
        if self.is_admitted(message) {
            return Some(message);
        }
        // One of ours that this host did not send: of an earlier run, or of an automation.
        if TimestampedIdMint::is_formed_here(message.as_str()) {
            return None;
        }
        let is_on_its_way = |id: &MessageId| self.outgoing.get(id).is_some_and(|rec| !rec.is_in_draft());
        let went_out = self.commands.iter().filter(|(id, of)| &of.chat == session && !is_on_its_way(id));
        let has_come_since = |sent: &SentCommand| match self.timeline(session) {
            Some(chat) => {
                let came = sent.came_since(MadeKind::Said, chat.said_from_the_last());
                came.ids.iter().any(|(id, _)| *id == message.as_str())
            }
            None => !sent.had(message.as_str()),
        };
        let made_it = went_out.filter(|(_, of)| has_come_since(&of.sent)).max_by_key(|(_, of)| of.pressed);
        made_it.map(|(command, _)| command).filter(|command| self.is_admitted(command))
    }

    /// What the message `id` goes or went out as, if it is a command.
    pub fn command_of(&self, id: &MessageId) -> Option<&SentCommand> {
        self.commands.get(id).map(|of| &of.sent)
    }

    /// Whether an engine may have the message `id`, as far as what it is says that: a command that was only looked at
    /// did not go out.
    pub(crate) fn may_have_gone(&self, id: &MessageId) -> bool {
        self.commands.get(id).is_none_or(CommandSent::may_be_at_work)
    }

    /// Those of the messages `ids` that are commands.
    pub(crate) fn commands_of<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a MessageId>,
    ) -> BTreeMap<MessageId, SentCommand> {
        ids.into_iter().filter_map(|id| Some((id.clone(), self.command_of(id)?.clone()))).collect()
    }

    /// The permission tier the next prompt of `key` goes out in: the one chosen for it, else the one of
    /// the chat's last user message. A new chat is [`PermissionTier::Auto`]. `None` for a session whose
    /// last message this host does not know: it goes on as the engine has it until a tier is chosen.
    pub fn tier(&self, key: &DraftKey) -> Option<PermissionTier> {
        let chosen = self.chosen_tiers.get(key).copied();
        chosen.or_else(|| self.pressed_tier(key)).or_else(|| self.submitted_tier(key))
    }

    /// The tier the user sent the last message of the chat of `key` in, whether the engine has it or nobody knows.
    /// It is what they chose, in this run or in an earlier one, and not what an engine may still be in
    /// ([`Self::submitted_tier`]).
    fn pressed_tier(&self, key: &DraftKey) -> Option<PermissionTier> {
        self.pressed_in(key).map(|(_, _, tier)| tier)
    }

    /// The last press that says in what tier the chat of `key` goes on, with its message.
    fn pressed_in(&self, key: &DraftKey) -> Option<(Press, &MessageId, PermissionTier)> {
        let unanswered = self.submissions.values().filter(|sent| self.may_be_taken(sent, key));
        let unanswered = unanswered.map(|sent| (sent.pressed, &sent.submission));
        let goes_out = |rec: &&OutgoingRecord| rec.wish != OutgoingWish::Drop && !rec.is_in_draft();
        let on_its_way = self.outgoing.values().filter(goes_out).filter(|rec| rec.belongs_to_chat(key));
        let on_its_way = on_its_way.map(|rec| (rec.pressed, &rec.submission));
        let last = key.session.as_ref().and_then(|session| self.last_press.get(session));
        let last = last.and_then(|last| Some((last.pressed, &last.message, last.tier?)));
        let said = unanswered.chain(on_its_way);
        let said = said.filter_map(|(pressed, sent)| Some((pressed, &sent.message_id, self.tier_after(sent)?)));
        said.chain(last).max_by_key(|(pressed, ..)| *pressed)
    }

    /// The tier the chat of `sent` goes on in, if that says one.
    pub(crate) fn tier_after(&self, sent: &PromptSubmissionSnapshot) -> Option<PermissionTier> {
        let of_chat = self.goes_on.get(&sent.message_id).map(|on| on.tier);
        of_chat.or_else(|| tier_of_submission(sent))
    }

    /// The model the chat of `sent` goes on with, and its variant, if that says one.
    fn model_after<'a>(
        &'a self,
        sent: &'a PromptSubmissionSnapshot,
    ) -> Option<(&'a EngineModelRef, Option<&'a ReasoningVariantId>)> {
        let of_chat = self.goes_on.get(&sent.message_id).map(|on| (&on.model, &on.variant));
        let (model, variant) = of_chat.unwrap_or((&sent.model, &sent.variant));
        Some((model.as_ref()?, variant.as_ref()))
    }

    /// [`Self::model_after`] as it is kept of a chat.
    pub(crate) fn last_model(&self, sent: &PromptSubmissionSnapshot) -> Option<LastModel> {
        let (model, variant) = self.model_after(sent)?;
        Some(LastModel { message_id: sent.message_id.clone(), model: model.clone(), variant: variant.cloned() })
    }

    /// The press `message` is of, as far as anybody here knows.
    pub(crate) fn press_of(&self, message: &MessageId) -> Press {
        let sent = self.submissions.get(message).map(|sent| sent.pressed);
        let sent = sent.or_else(|| Some(self.outgoing.get(message)?.pressed));
        let last = || self.last_press.values().find(|last| last.message == *message).map(|last| last.pressed);
        sent.or_else(last).unwrap_or_default()
    }

    /// Whether `found`, the last message the history of `session` names, came after `known`, by which the chat goes on
    /// since the press `since`. Of what was sent from here the presses say that, and whatever is of before the runs
    /// that are known came before them. Of anything else its place in the chat says it.
    pub(crate) fn is_after(&self, session: &SessionId, found: &MessageId, since: Press, known: &MessageId) -> bool {
        let pressed = self.press_of(found);
        if pressed != since && (pressed.is_known() || TimestampedIdMint::is_formed_here(found.as_str())) {
            return pressed > since;
        }
        let place = |message: &MessageId| {
            let chat = self.timeline(session)?;
            let waits = chat.dock().queue().iter().map(|queued| queued.id.as_str());
            chat.from_the_first().map(|said| said.id.as_str()).chain(waits).position(|id| id == message.as_str())
        };
        match place(known) {
            Some(known) => place(found) > Some(known),
            None => found != known && !since.is_known(),
        }
    }

    /// Everything that was pressed here was so after the press `last` of the runs before.
    pub(crate) fn presses_go_on_from(&mut self, last: Press) {
        let Self { outgoing, submissions, last_press, last_agents, last_models, confirmed_tier_seq, unsent, .. } = self;
        let mut presses: Vec<&mut Press> = self.commands.values_mut().map(|of| &mut of.pressed).collect();
        for rec in outgoing.values_mut() {
            presses.push(&mut rec.pressed);
            presses.extend(rec.unclear.iter_mut().map(|sent| &mut sent.pressed));
        }
        for sent in submissions.values_mut() {
            presses.push(&mut sent.pressed);
            presses.extend(sent.unclear.iter_mut().map(|sent| &mut sent.pressed));
            presses.extend(sent.seq.earlier.iter_mut());
            presses.extend(sent.sent_before_seq.iter_mut().filter_map(|seq| seq.earlier.as_mut()));
        }
        presses.extend(last_press.values_mut().map(|last| &mut last.pressed));
        presses.extend(last_agents.values_mut().map(|(since, _)| since));
        presses.extend(last_models.values_mut().map(|(since, _)| since));
        presses.extend(confirmed_tier_seq.values_mut().filter_map(|seq| seq.earlier.as_mut()));
        presses.extend(unsent.presses_mut());
        presses.into_iter().for_each(|press| press.goes_on_from(last));
    }

    /// Whether an engine may have `record`, which nobody confirmed, in the chat of `key`.
    fn may_be_taken(&self, record: &SubmissionRecord, key: &DraftKey) -> bool {
        let session = key.session.as_ref();
        (record.is_on_its_way() || record.is_unknown())
            && (record.key == *key || session.is_some() && record.submission.session_id.as_ref() == session)
    }

    /// The narrowest and widest permission tiers the engine may currently be in for the chat of `key`.
    /// Every unanswered (sending or unconfirmed) submission after the last confirmed tier counts as possibly
    /// taken by the engine, and so does every other request for a tier: the wider tier is assumed for what may run, and
    /// any turn start switches the engine whenever this range is not guaranteed to be exactly the user's choice.
    pub(crate) fn engine_tier_bounds(&self, key: &DraftKey) -> Option<(PermissionTier, PermissionTier)> {
        let session = key.session.as_ref();
        let confirmed_seq =
            session.and_then(|session| self.confirmed_tier_seq.get(session)).cloned().unwrap_or_default();
        let mut bounds: Option<(PermissionTier, PermissionTier)> = None;
        let mut include = |tier: PermissionTier| {
            bounds = Some(match bounds {
                None => (tier, tier),
                Some((narrow, wide)) => (
                    if tier_rank(tier) < tier_rank(narrow) { tier } else { narrow },
                    if tier_rank(tier) > tier_rank(wide) { tier } else { wide },
                ),
            });
        };
        if let Some((_, last)) = session.and_then(|session| self.last_agents.get(session)) {
            include(PermissionTier::from_agent_name(last.agent.as_deref()));
        }
        let asked = self.tiers_asked.iter().filter(|asked| Some(&asked.session) == session);
        asked.filter(|asked| asked.seq > confirmed_seq).for_each(|asked| include(asked.tier));
        for record in self.submissions.values().filter(|record| self.may_be_taken(record, key)) {
            if record.seq > confirmed_seq
                && let Some(tier) = tier_of_submission(&record.submission)
            {
                include(tier);
            }
            if *record.sent_before_seq.as_ref().unwrap_or(&record.seq) > confirmed_seq
                && let Some(tier) = record.sent_before.as_ref().and_then(tier_of_submission)
            {
                include(tier);
            }
        }
        bounds.or_else(|| key.session.is_none().then_some((PermissionTier::Auto, PermissionTier::Auto)))
    }

    /// Whether the engine must be told to switch to `want` before starting a turn in `key`. True whenever the
    /// engine is not guaranteed to be in `want` (and only `want`).
    pub(crate) fn needs_tier_switch(&self, key: &DraftKey, want: PermissionTier) -> bool {
        // What still goes out before it may leave the engine in another one.
        let goes_before = |rec: &OutgoingRecord| {
            matches!(rec.place, OutgoingPlace::Here { .. } | OutgoingPlace::Leaving { .. }) && rec.belongs_to_chat(key)
        };
        let is_other = |rec: &OutgoingRecord| tier_of_submission(&rec.submission).is_some_and(|tier| tier != want);
        self.engine_tier_bounds(key) != Some((want, want))
            || self.outgoing.values().any(|rec| goes_before(rec) && is_other(rec))
    }

    /// The widest permission tier the engine may currently be in for the chat of `key`, whatever was chosen for
    /// the next prompt since. An unanswered send counts as possibly taken (the wider tier is assumed); a
    /// definitely refused prompt does not, nor does an unanswered attempt superseded by a later confirmed switch.
    pub fn submitted_tier(&self, key: &DraftKey) -> Option<PermissionTier> {
        self.engine_tier_bounds(key).map(|(_, widest)| widest)
    }

    /// The model the chat of `key` works with and its variant: that of the prompt on its way, whoever
    /// changed the session meanwhile, else that of the last one its session took. A prompt that was refused
    /// started nothing, and one nobody knows the outcome of came back with its own, which goes with it. `None` for a new
    /// chat, and for a session this host knows no model of.
    pub fn bound_model(&self, key: &DraftKey) -> Option<(&EngineModelRef, Option<&ReasoningVariantId>)> {
        let is_back = |record: &SubmissionRecord| {
            let has_its_own = self.drafts.get(key).is_some_and(|draft| draft.model.is_some());
            matches!(record.state, SubmissionState::Unconfirmed { .. }) && has_its_own
        };
        let sent = self.latest_submission(key).filter(|record| record.is_on_its_way() || is_back(record));
        let last = || self.last_models.get(key.session.as_ref()?).map(|(_, last)| (&last.model, last.variant.as_ref()));
        sent.and_then(|record| self.model_after(&record.submission)).or_else(last)
    }

    /// The model of the last press in the chat of `key` that is on its way or that its session took, in whatever window
    /// that was.
    pub(crate) fn pressed_on(&self, key: &DraftKey) -> Option<(&EngineModelRef, Option<&ReasoningVariantId>)> {
        let taken = key.session.as_ref().and_then(|session| self.last_models.get(session));
        let is_later = |rec: &&OutgoingRecord| taken.is_none_or(|(pressed, _)| rec.pressed > *pressed);
        match (self.last_to_go_out(key).filter(is_later), taken) {
            (Some(rec), _) => self.model_after(&rec.submission),
            (None, taken) => taken.map(|(_, last)| (&last.model, last.variant.as_ref())),
        }
    }

    /// The last press in the chat of `key` that is on its way and says a model.
    fn last_to_go_out(&self, key: &DraftKey) -> Option<&OutgoingRecord> {
        let goes_out = |rec: &&OutgoingRecord| rec.wish != OutgoingWish::Drop && !rec.is_in_draft();
        let of_chat = self.outgoing.values().filter(goes_out).filter(|rec| rec.belongs_to_chat(key));
        of_chat.filter(|rec| self.model_after(&rec.submission).is_some()).max_by_key(|rec| rec.pressed)
    }

    /// The model the next message of `key` goes on when none is picked for it, and its variant, which is who pays. A
    /// message that came back into the composer has its own for as long as anything of it is there; whatever else is
    /// written goes on the one of the chat.
    pub fn next_model(&self, key: &DraftKey) -> Option<(&EngineModelRef, Option<&ReasoningVariantId>)> {
        let came_back = self.drafts.get(key).and_then(|draft| Some((draft.model.as_ref()?, draft.variant.as_ref())));
        came_back.or_else(|| self.bound_model(key))
    }

    pub fn timeline(&self, session: &SessionId) -> Option<&SessionTimeline> {
        self.timelines.get(session)
    }

    /// Whether all that was said in `session` is here: its history was read, or it began here. What only the live stream
    /// told may begin in the middle of it: a chat goes on by itself before anybody opens it.
    pub fn has_all_of(&self, session: &SessionId) -> bool {
        self.timeline(session).is_some_and(|timeline| {
            !timeline.awaiting_snapshot() && (timeline.is_read() || self.begun.contains(session))
        })
    }

    /// The card of the call that is the part `call` of `message` in `session`.
    pub fn card(&self, session: &SessionId, message: &MessageId, call: &PartId) -> Option<&ToolDisplaySnapshotV1> {
        let parts = &self.timeline(session)?.message(message)?.parts;
        parts.iter().find(|part| part.id == *call).and_then(|part| match &part.content {
            timeline::PartContent::ToolCall(call) => Some(&call.display),
            _ => None,
        })
    }

    /// Whether `call` of `session` was carried out, which it only is once the user allowed what it asked for.
    pub fn has_run_as_allowed(&self, session: &SessionId, call: &PartId) -> bool {
        let messages = self.timeline(session).map(SessionTimeline::messages).unwrap_or_default();
        let mut parts = messages.iter().rev().flat_map(|message| &message.parts);
        parts.find(|part| part.id == *call).is_some_and(|part| match &part.content {
            timeline::PartContent::ToolCall(call) => call.display.has_run_as_allowed(),
            _ => false,
        })
    }

    /// Where `viewport` is scrolled; a window that never scrolled follows the tail.
    pub fn scroll_anchor(&self, viewport: &ViewportKey) -> ScrollAnchor {
        self.viewports.get(viewport).cloned().unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// The text of the draft is this now.
    EditDraft {
        key: DraftKey,
        text: String,
    },
    /// The user typed this behind what the draft says.
    AppendToDraft {
        key: DraftKey,
        typed: String,
    },
    /// This goes behind what the draft says, unless it ends with it already.
    AddToDraft {
        key: DraftKey,
        words: String,
    },
    /// The user took the last character away.
    DeleteBackward {
        key: DraftKey,
    },
    SetDraftAttachments {
        key: DraftKey,
        attachments: Vec<AttachmentRef>,
    },
    SetDraftModel {
        key: DraftKey,
        model: Option<EngineModelRef>,
        variant: Option<ReasoningVariantId>,
    },
    SetDraftAgent {
        key: DraftKey,
        agent: Option<String>,
    },
    /// The next prompts of this chat go out in `tier`. What was sent before keeps its own.
    SelectTier {
        key: DraftKey,
        tier: PermissionTier,
    },
    /// The next prompts of this chat go out on what was picked. What was sent before keeps its own.
    PickModel {
        key: DraftKey,
        pick: ModelPick,
    },
    /// The drafts of this window go with it, but their texts are still the unsent ones of their chats.
    WindowClosed {
        window: WindowId,
    },
    /// The unsent texts earlier runs kept on this computer.
    UnsentRead {
        texts: UnsentTexts,
    },
    /// A window shows the chat of this draft: what was typed there and not sent is there again.
    ChatShown {
        key: DraftKey,
    },
    /// An admission outcome learned outside a submit call (event stream); replays are idempotent.
    AdmissionSettled {
        message_id: MessageId,
        admission: PromptAdmission,
    },
    /// Adds a file to a draft. An audio or video file with its content digest starts (or joins) a
    /// transcript prefetch at once (#233).
    AttachToDraft {
        key: DraftKey,
        attachment: AttachmentRef,
        content: Option<Sha256Digest>,
    },
    /// Something was picked from the list of the composer.
    PickOffer {
        key: DraftKey,
        picked: composer::Picked,
    },
    /// The user took another folder for the new chat of `from`, which is that of `to` now.
    NewChatMoved {
        from: DraftKey,
        to: DraftKey,
    },
    /// Adds a file to a draft while its content is still being read. [`Command::AttachmentRead`]
    /// ends the reading.
    AttachUnread {
        key: DraftKey,
        attachment: AttachmentRef,
    },
    /// The file of an attachment added by [`Command::AttachUnread`] was read. The digest of an audio
    /// or video file starts its transcript. Nothing happens when no draft waits for it any more.
    AttachmentRead {
        key: DraftKey,
        url: String,
        content: Option<FileVersion>,
    },
    /// Removes a file from a draft; a prefetch nothing holds any more is cancelled.
    RemoveDraftAttachment {
        key: DraftKey,
        url: String,
    },
    TranscriptProgress {
        prefetch: PrefetchKey,
        state: TranscriptPrefetchState,
    },
    /// The bindings the host verified; only these keep a first-party tool authority (#587, #879).
    SetTrustedToolBindings {
        bindings: TrustedBindingSet,
    },
    /// The engine event stream dropped; every timeline waits for a history snapshot. The engine may be there all the same.
    StreamDisconnected,
    /// The engine is gone, and its stream with it: it will not tell the end of a turn that a go-back waits for.
    EngineGone,
    /// The engine ended while the user was still asked about these calls of `session`.
    EndUnanswered {
        session: SessionId,
        calls: BTreeSet<PartId>,
    },
    /// The event stream is back under `generation`.
    StreamReconnected {
        generation: EngineGeneration,
    },
    LiveEvent {
        session: SessionId,
        event: LiveEvent,
    },
    ApplyHistory {
        session: SessionId,
        snapshot: HistorySnapshot,
    },
    SetScrollAnchor {
        viewport: ViewportKey,
        anchor: ScrollAnchor,
    },
    /// Sends a queued follow-up of the chat `key`, which works in `directory`, at once, in the tier that shows: what
    /// the engine does now is ended for it.
    SendNow {
        key: DraftKey,
        directory: CanonicalDirectory,
        item: InboxItemId,
    },
    /// The engine was asked for `request` and answered, or cannot any more.
    SendNowAnswered {
        request: SendNow,
        result: Result<(), ControlFailure>,
    },
    /// The engine was asked to compact `session` (in `tier`) and answered, or cannot any more.
    CompactAnswered {
        session: SessionId,
        tier: Option<PermissionTier>,
        result: Result<(), ControlFailure>,
    },
    /// Stops the running turn and the subagents that work for this chat; a second request while stopping sends
    /// nothing.
    RequestStop {
        session: SessionId,
    },
    /// What became of a control of [`SessionService::edit_message`] or [`SessionService::undo_edit`].
    CheckpointAnswered {
        session: SessionId,
        result: Result<(), ControlFailure>,
    },
    /// These are all the projects and chats the engine keeps.
    ChatsListed(ChatListing),
    /// The chat `session` is called `name` from now on.
    ChatRenamed {
        session: SessionId,
        name: String,
    },
    /// The chat `session` was deleted, or put away: that one keeps what was typed in it.
    ChatGone {
        session: SessionId,
        is_deleted: bool,
    },
    /// The one that is signed in changed, or was read, and none is there without a name. What was read of the chats was
    /// read for the one before; the chats themselves, and what the user wrote and did not send yet, are this computer's.
    AccountChanged(SignedIn),
    /// It is known who is signed in now, or that nobody is. No engine is asked for a message or gets one before that. It
    /// may be told as often as anybody looks.
    AccountIs(SignedIn),
    /// The sign-in is there and could not be read, so it is not known who that is.
    AccountUnread,
    /// The files of earlier runs were looked at, and [each that could be read](Self::UnsentRead) was: `is_all` when that
    /// is every one of them.
    UnsentLooked {
        is_all: bool,
    },
    /// A window opened the chat `session` in `directory`.
    ChatOpened {
        session: SessionId,
        directory: CanonicalDirectory,
    },
    /// The engine has a session that works for another one.
    HelperFound(Helper),
    /// The engine of `generation` asks the user something.
    ElicitationAsked {
        generation: EngineGeneration,
        prompt: ElicitationPrompt,
    },
    /// The asker no longer waits: it was answered here or elsewhere, taken back, or waited too long.
    ElicitationSettled {
        id: ElicitationRequestId,
        resolution: ElicitationResolution,
    },
    /// The user filled in the field at this index of the question `id`.
    EditElicitation {
        id: ElicitationRequestId,
        field: usize,
        edit: ElicitationEdit,
    },
    /// What became of a reply of [`SessionService::settle_elicitation`].
    ElicitationReplied {
        reply: ElicitationReply,
        result: Result<(), ControlFailure>,
    },
}

/// Why a waiting go-back (`Revert`) wish could not complete and was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckpointDropReason {
    /// The chat is still busy after waiting for the turn to end.
    Busy,
    /// The engine refused the go-back request.
    Refused,
    /// No engine was reachable.
    EngineOffline,
    /// The engine disconnected or changed generation while waiting.
    EngineChanged,
    /// The signed-in account changed while waiting.
    AccountChanged,
    /// The chat changed meanwhile (a new message or another go-back).
    ChatChanged,
}

/// Plain notice emitted when a waiting go-back wish is dropped or fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointNotice {
    pub key: DraftKey,
    pub reason: CheckpointDropReason,
}

/// Work the host must do for the session domain, drained with
/// [`SessionService::take_effects`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionEffect {
    Prefetch(PrefetchEffect),
    Dock(DockEffect),
    Control(EngineControl),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("no draft exists for this window, workspace and session")]
    NoDraft,
    #[error("no submission has this message id")]
    UnknownSubmission,
    #[error(transparent)]
    IdMint(#[from] IdError),
    #[error("the engine has reported nothing for this session")]
    UnknownSession,
    #[error("the history snapshot is older than the timeline")]
    StaleSnapshot,
    #[error("the request was refused: {0:?}")]
    Dock(DockRefusal),
}

/// Result of a read-only reconciliation of an ambiguous submission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileOutcome {
    Accepted,
    Absent,
    StillUnknown,
}

/// The engine did not say what there is to call, which is not that there is nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the engine did not say what there is to call")]
pub struct CallsUnread;

/// Sends one submission to the engine and reports its admission.
pub trait PromptTransportPort: Send + Sync {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission;
    /// What a message in `directory` calls by `name`, of several things what the user `picked`. `None` when nothing
    /// there is called so: it is sent as it was written then.
    fn called(
        &self,
        _directory: &CanonicalDirectory,
        _name: &str,
        _picked: Option<CallKind>,
    ) -> Result<Option<CallKind>, CallsUnread> {
        Ok(None)
    }
    /// Sends `submission` as `call`.
    fn call(&self, submission: &PromptSubmissionSnapshot, _call: &SlashCall<'_>) -> PromptAdmission {
        self.submit(submission)
    }
}

/// Read-only check whether a message was admitted (inbox, exact message read, in-flight
/// events). Reading nothing is not proof of absence.
pub trait PromptReconcilePort: Send + Sync {
    fn probe_admitted(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome;
    /// Read-only check distinguishing a queued prompt still in the inbox from one already delivered.
    fn probe_queued(&self, session: &SessionId, message: &MessageId) -> QueuedProbe {
        match self.probe_admitted(session, message) {
            ReconcileOutcome::Absent => QueuedProbe::Absent,
            ReconcileOutcome::Accepted => QueuedProbe::Delivered,
            ReconcileOutcome::StillUnknown => QueuedProbe::StillUnknown,
        }
    }
    /// What waits in the queue of `session`. `None` when the engine does not say.
    fn in_queue(&self, _session: &SessionId) -> Option<Vec<WaitsThere>> {
        None
    }
    /// The chat of `submission` before the command `name` goes to it. `None` when the engine does not say.
    fn before_command(&self, _submission: &PromptSubmissionSnapshot, name: &str) -> Option<SentCommand> {
        Some(SentCommand { name: name.to_owned(), ..SentCommand::default() })
    }
    /// Whether `sent`, the command of `submission`, left something in its chat.
    fn probe_command(&self, _submission: &PromptSubmissionSnapshot, _sent: &SentCommand) -> ReconcileOutcome {
        ReconcileOutcome::StillUnknown
    }
}

/// Engine operations the session domain needs.
pub trait Ports: PromptTransportPort + PromptReconcilePort {}

impl<T: PromptTransportPort + PromptReconcilePort> Ports for T {}

#[cfg(test)]
mod tests;
