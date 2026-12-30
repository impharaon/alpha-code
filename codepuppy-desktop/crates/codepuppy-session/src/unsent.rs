//! The drafts and the messages on their way, as they outlive the application (I-41, T15).
//!
//! One document on the disk (`UnsentTextsFileStore`, one writer on the host lane) holds:
//! 1. every draft by its [`DraftId`], with all there is of it as one value ([`Written`]);
//! 2. every message that left a composer by its `MessageId`, from the press until it has ended;
//! 3. every comment that is being written ([`CommentWriting`]). It is of its window and no part of a draft, which
//!    two windows may have, until it is put down; and
//! 4. every chat one of those is in and no engine has named yet ([`Unproven`]): no other list has it.
//!
//! It crosses in one step: [`SessionService::take_for_sending`] makes a message of a draft, [`SessionService::put_back`] a
//! draft of a message. No draft has the words of a message on its way, and no words, chat or window ever say that
//! two things are the same one.
//!
//! A composer has one draft of the map. One that no composer has waits there for a window that shows its chat. When it
//! is a message that came back while something newer was written, the chat shows it [beside] the composer.

pub mod beside;
mod taken_back;

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{MessageId, SessionId, WindowId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{
    AmbiguousSendCause, ChangeSide, CommentId, CommentedLine, DefiniteSendError, PromptSubmissionSnapshot,
};
use serde::{Deserialize, Serialize};

use crate::called::{self, KeptCall};
use crate::chats::Unproven;
use crate::comments::{Claim, CommentWriting, ReviewComment};
use crate::composer::{mention_parts, mentioned_in};
use crate::left_by_another::{AccountSeen, Left, Whose};
use crate::on_its_way::{Repeated, Unclear, there_in, without};
use crate::outgoing::{ChatWas, LeavingStep, OutgoingPlace, OutgoingRecord, OutgoingWish, UnknownFence};
use crate::service::PreparedPrompt;
use crate::stopped::{self, StoppedTurn};
use crate::{
    AttachmentRef, CommandSent, Draft, DraftKey, GoesOn, KnownChat, LastModel, LastPress, ModelPick, Press,
    SessionService, Snapshot, SubmissionRecord, SubmissionState,
};

/// `v` of the document this build reads and writes. It reads no other one.
const VERSION: u32 = 10;

/// A message the user edits in a composer, and what that had before.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Aside {
    /// The message that is edited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) of: Option<MessageId>,
    /// The draft that was in the composer. It is one all the same: whatever is heard of its messages, or done with it in
    /// another window, happens to it, and what was sent or taken away since does not come back. `None` when the
    /// composer was empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) before: Option<DraftId>,
    /// What the message said and took along, as it came there.
    pub(crate) edited: Draft,
    /// Review comments restored from the edited message onto the composer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) edited_comments: Vec<ReviewComment>,
    /// The user takes the edit back, or it is one of an earlier run: whether it is over the chat says.
    #[serde(skip, default = "of_an_earlier_run")]
    pub(crate) is_undone: bool,
}

const fn of_an_earlier_run() -> bool {
    true
}

impl Aside {
    /// The numbers of this run are higher than `last`, the last one of the run before.
    fn goes_on_from(&mut self, last: u64) {
        self.before.iter_mut().for_each(|DraftId(id)| *id += last);
    }

    /// `now` is as the edit began: nobody wrote, attached, or changed comments.
    pub(crate) fn is_untouched(&self, now: &Draft, now_comments: &[ReviewComment]) -> bool {
        (&now.text, &now.attachments) == (&self.edited.text, &self.edited.attachments)
            && now_comments == self.edited_comments.as_slice()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum PersistedSide {
    Old,
    New,
}

impl From<ChangeSide> for PersistedSide {
    fn from(side: ChangeSide) -> Self {
        match side {
            ChangeSide::Old => Self::Old,
            ChangeSide::New => Self::New,
        }
    }
}

impl From<PersistedSide> for ChangeSide {
    fn from(side: PersistedSide) -> Self {
        match side {
            PersistedSide::Old => Self::Old,
            PersistedSide::New => Self::New,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedLine {
    path: String,
    side: PersistedSide,
    line: u32,
    is_changed: bool,
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    excerpt: Option<String>,
    turn: MessageId,
    patch: Sha256Digest,
}

impl From<&CommentedLine> for PersistedLine {
    fn from(of: &CommentedLine) -> Self {
        Self {
            path: of.path.clone(),
            side: of.side.into(),
            line: of.line,
            is_changed: of.is_changed,
            text: of.text.clone(),
            excerpt: of.excerpt.clone(),
            turn: of.turn.clone(),
            patch: of.patch,
        }
    }
}

impl From<PersistedLine> for CommentedLine {
    fn from(of: PersistedLine) -> Self {
        let PersistedLine { path, side, line, is_changed, text, excerpt, turn, patch } = of;
        Self { path, side: side.into(), line, is_changed, text, excerpt, turn, patch }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PersistedComment {
    id: u64,
    revision: u32,
    #[serde(flatten)]
    line: PersistedLine,
    note: String,
}

/// A [`CommentWriting`] as it is on the disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PersistedWriting {
    draft: DraftKey,
    line: PersistedLine,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    began: Option<PersistedComment>,
    text: String,
}

impl From<CommentWriting> for PersistedWriting {
    fn from(CommentWriting { draft, line, began, text }: CommentWriting) -> Self {
        Self { draft, line: PersistedLine::from(&line), began: began.map(PersistedComment::from), text }
    }
}

impl From<PersistedWriting> for CommentWriting {
    fn from(PersistedWriting { draft, line, began, text }: PersistedWriting) -> Self {
        Self { draft, line: line.into(), began: began.map(ReviewComment::from), text }
    }
}

impl From<&ReviewComment> for PersistedComment {
    fn from(c: &ReviewComment) -> Self {
        Self { id: c.id.0, revision: c.revision, line: PersistedLine::from(&c.line), note: c.note.clone() }
    }
}

impl From<ReviewComment> for PersistedComment {
    fn from(c: ReviewComment) -> Self {
        Self::from(&c)
    }
}

impl From<PersistedComment> for ReviewComment {
    fn from(c: PersistedComment) -> Self {
        Self { id: CommentId(c.id), revision: c.revision, line: c.line.into(), note: c.note }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PersistedClaim {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    taken: Vec<PersistedComment>,
    #[serde(default)]
    is_sure: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    outdated: Vec<u64>,
}

impl From<&Claim> for PersistedClaim {
    fn from(claim: &Claim) -> Self {
        Self {
            taken: claim.taken.iter().map(PersistedComment::from).collect(),
            is_sure: claim.is_sure,
            outdated: claim.outdated.iter().map(|id| id.0).collect(),
        }
    }
}

impl From<PersistedClaim> for Claim {
    fn from(claim: PersistedClaim) -> Self {
        Self {
            taken: claim.taken.into_iter().map(ReviewComment::from).collect(),
            is_sure: claim.is_sure,
            outdated: claim.outdated.into_iter().map(CommentId).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PersistedRepeated {
    pub(crate) message: MessageId,
    pub(crate) text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_cleared: bool,
}

impl From<&Repeated> for PersistedRepeated {
    fn from(r: &Repeated) -> Self {
        Self { message: r.message.clone(), text: r.text.clone(), is_cleared: r.is_cleared }
    }
}

impl From<PersistedRepeated> for Repeated {
    fn from(r: PersistedRepeated) -> Self {
        Self { message: r.message, text: r.text, is_cleared: r.is_cleared }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PersistedUnclear {
    pressed: Press,
    #[serde(default)]
    pub(crate) whose: Whose,
    submission: PromptSubmissionSnapshot,
    draft: Draft,
    comments: PersistedClaim,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    repeats: Vec<MessageId>,
    /// The engine did not take it, which is known then: it is the message it was all the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refused: Option<DefiniteSendError>,
}

impl From<&Unclear> for PersistedUnclear {
    fn from(u: &Unclear) -> Self {
        Self {
            pressed: u.pressed,
            whose: u.whose.clone(),
            submission: u.submission.clone(),
            draft: u.draft.clone(),
            comments: PersistedClaim::from(&u.comments),
            repeats: u.repeats.clone(),
            refused: None,
        }
    }
}

impl From<PersistedUnclear> for Unclear {
    fn from(u: PersistedUnclear) -> Self {
        Self {
            pressed: u.pressed,
            whose: u.whose,
            submission: u.submission,
            draft: u.draft,
            comments: Claim::from(u.comments),
            repeats: u.repeats,
        }
    }
}

/// An [`OutgoingRecord`] as it is on the disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PersistedOutgoing {
    pub(crate) key: DraftKey,
    pub(crate) pressed: Press,
    #[serde(default)]
    pub(crate) whose: Whose,
    pub(crate) submission: PromptSubmissionSnapshot,
    pub(crate) confirmed: Draft,
    #[serde(default)]
    pub(crate) comments: PersistedClaim,
    pub(crate) place: OutgoingPlace,
    #[serde(default)]
    pub(crate) wish: OutgoingWish,
    #[serde(default)]
    pub(crate) starts_chat: bool,
    #[serde(default)]
    pub(crate) ends_edit: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) repeats: Vec<PersistedRepeated>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) unclear: Vec<PersistedUnclear>,
    #[serde(default)]
    pub(crate) is_unclear: bool,
    #[serde(default)]
    pub(crate) model_decided: bool,
    #[serde(default)]
    pub(crate) is_replaced: bool,
}

impl PersistedOutgoing {
    pub(crate) fn from_record(rec: &OutgoingRecord) -> Self {
        Self {
            key: rec.key.clone(),
            pressed: rec.pressed,
            whose: rec.whose.clone(),
            submission: rec.submission.clone(),
            confirmed: rec.confirmed.clone(),
            comments: PersistedClaim::from(&rec.comments),
            place: rec.persisted_place(),
            wish: rec.wish,
            starts_chat: rec.starts_chat,
            ends_edit: rec.ends_edit,
            repeats: rec.repeats.iter().map(PersistedRepeated::from).collect(),
            unclear: rec.unclear.iter().map(PersistedUnclear::from).collect(),
            is_unclear: rec.is_unclear,
            model_decided: rec.model_decided,
            is_replaced: rec.is_replaced,
        }
    }

    pub(crate) fn into_record(self) -> OutgoingRecord {
        OutgoingRecord {
            key: self.key,
            pressed: self.pressed,
            whose: self.whose,
            submission: self.submission,
            confirmed: self.confirmed,
            comments: Claim::from(self.comments),
            place: self.place,
            wish: self.wish,
            starts_chat: self.starts_chat,
            ends_edit: self.ends_edit,
            repeats: self.repeats.into_iter().map(Repeated::from).collect(),
            unclear: self.unclear.into_iter().map(Unclear::from).collect(),
            is_unclear: self.is_unclear,
            model_decided: self.model_decided,
            is_replaced: self.is_replaced,
            from_restart: true,
            is_of_unread: false,
            held_since: None,
            saved_for: None,
            disk_dirty: false,
            is_unwritten: false,
            active_step: None,
            failures: 0,
            retry_at_ms: None,
            chat_was: ChatWas::AtWork,
            is_to_edit: false,
            has_begun: false,
            beside: BTreeSet::new(),
        }
    }
}

/// Which draft it is, for as long as it is one: made with it, and gone when it is sent or emptied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct DraftId(u64);

/// All there is of a draft. What is in here is kept, comes back and goes to another window together; nothing else
/// says which part of a draft counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Written {
    #[serde(flatten)]
    pub(crate) draft: Draft,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) comments: Vec<ReviewComment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tier: Option<PermissionTier>,
    /// The model that was picked for it, and with that who pays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pick: Option<ModelPick>,
    /// The messages that came back into it, with their words at the beginning of its text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) back: Vec<PersistedRepeated>,
    /// Those of them that went out, as they did: nobody knows the outcome, or the engine refused them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unclear: Vec<PersistedUnclear>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before_edit: Option<Aside>,
}

/// Whether the user sees anything in `draft` and its `comments` that they wrote or attached.
fn is_seen(draft: &Draft, comments: &[ReviewComment]) -> bool {
    draft.says_something() || !comments.is_empty()
}

/// Whether there is anything of the user in them, whether they see it yet or not.
fn has_content(draft: &Draft, comments: &[ReviewComment]) -> bool {
    is_seen(draft, comments) || draft.is_unseen()
}

impl Written {
    /// The user wrote or attached something.
    fn has_content(&self) -> bool {
        has_content(&self.draft, &self.comments)
    }

    /// Nothing is written in it, and no message is edited in it: at most something is chosen. That is no draft. It
    /// belongs to its window and ends with it: a new chat begins as the settings say, any other goes on as its last
    /// message says.
    fn is_choice(&self) -> bool {
        !self.has_content() && self.before_edit.is_none()
    }

    fn is_blank(&self) -> bool {
        self.is_choice() && self.draft.is_blank() && self.tier.is_none() && self.pick.is_none()
    }

    /// Whether `now` tells the engine what this does. In which tier it goes out is no part of that, on which model only the
    /// press says ([`SessionService::sent_before`]), and a file whose digest is known by now is no other one.
    fn tells_the_same(&self, now: &Self) -> bool {
        let told = |of: &Self| {
            let Draft { text, attachments, agent, mentions, .. } = of.draft.clone();
            (mention_parts(&text, &mentions), text, attachments, agent, of.comments.clone())
        };
        let version = |of: &Self, file: &AttachmentRef| of.draft.revisions.get(&file.url).copied();
        let mut files = now.draft.attachments.iter();
        told(self) == told(now)
            && files.all(|file| crate::prompt::same_revision(version(self, file).as_ref(), version(now, file).as_ref()))
    }

    /// Whether `now` is this, whatever model either goes out on and whatever became of the messages in it.
    fn is_but_for_its_model(&self, now: &Self) -> bool {
        let Self { draft: Draft { model, variant, made_of, .. }, unclear, .. } = self.clone();
        let draft = Draft { model, variant, made_of, ..now.draft.clone() };
        *self == Self { draft, unclear, ..now.clone() }
    }

    /// Takes the messages `is_gone` names out of it, with everything they had and those they repeated: what one of
    /// them said the engine has, or nobody wants it any more.
    fn lose(&mut self, is_gone: impl Fn(&MessageId) -> bool) {
        let gone = self.unclear.iter().filter(|sent| is_gone(&sent.submission.message_id));
        let repeated: BTreeSet<MessageId> = gone.flat_map(|sent| sent.repeats.iter().cloned()).collect();
        let is_gone = |id: &MessageId| is_gone(id) || repeated.contains(id);
        let back: Vec<Repeated> = self.back.iter().cloned().map(Repeated::from).collect();
        let there = there_in(&self.draft.text, &back);
        self.draft.text = without(&self.draft.text, &back, is_gone);
        let is_taken = |id: &MessageId| is_gone(id) && there.contains(id);
        for sent in self.unclear.iter().filter(|sent| is_taken(&sent.submission.message_id)) {
            let (had, revisions) = (&sent.draft, &self.draft.revisions);
            self.draft.attachments.retain(|file| {
                !had.attachments.contains(file)
                    || !crate::prompt::same_revision(had.revisions.get(&file.url), revisions.get(&file.url))
            });
            let sent = Claim::from(sent.comments.clone());
            self.comments.retain(|comment| !sent.taken().iter().any(|taken| taken.is_same_revision(comment)));
        }
        self.draft.prune_revisions();
        self.draft.awaits_files_of.retain(|id| !is_taken(id));
        self.draft.loses_agent_of(is_gone);
        self.back.retain(|repeated| !is_gone(&repeated.message));
        self.unclear.retain(|sent| !is_gone(&sent.submission.message_id));
        if self.back.is_empty() {
            // The model was that of what is gone.
            (self.draft.model, self.draft.variant) = (None, None);
        }
    }
}

/// A draft as it is on the disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptDraft {
    /// Goes up with every change of any part of it.
    revision: u64,
    /// The composer it is in, was in last, or waits for.
    key: DraftKey,
    /// The higher, the later somebody typed in it.
    typed: u64,
    /// The last message of its chat while a window had it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<Press>,
    /// The message it is, which came back and was in no composer since: what is chosen in it was chosen as that was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    waits: Option<MessageId>,
    /// Its window was closed. What the open ones had comes back before it.
    #[serde(default)]
    is_left: bool,
    /// No window has it: it made room for a message that is edited, and is there again with the end of that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_beneath: bool,
    #[serde(flatten)]
    written: Written,
}

impl KeptDraft {
    /// Takes the messages `over` out of it. Whether something is left that somebody wrote.
    fn is_left_without(&mut self, over: &BTreeSet<MessageId>) -> bool {
        if !self.written.back.iter().any(|repeated| over.contains(&repeated.message)) {
            return true;
        }
        self.written.lose(|id| over.contains(id));
        // Where it is in a composer this goes on with the change as its own.
        self.revision += u64::from(self.waits.is_some() || self.is_left);
        !self.written.is_choice()
    }
}

/// The drafts and the messages on their way, as the disk is to have them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnsentTexts {
    /// The last press of send. It only goes up, whatever became of the message, and no other fact says which came later.
    pressed: Press,
    drafts: BTreeMap<DraftId, KeptDraft>,
    /// The comments that are being written, with what the user typed in them.
    pub(crate) writing: Vec<CommentWriting>,
    pub(crate) outgoing: BTreeMap<MessageId, PersistedOutgoing>,
    /// Those of all these messages that are commands.
    commands: BTreeMap<MessageId, CommandSent>,
    /// What the chats go on with that got one from beside the composer, by those messages.
    goes_on: BTreeMap<MessageId, GoesOn>,
    /// The last press each chat got the tier of, where nobody knows what became of another one: whatever is heard of
    /// that in the next run, it says which was the later one. Also where that press says nothing of the chat, and where
    /// nothing else is left of it. `models` has
    /// the model each of these chats goes on with.
    last: BTreeMap<SessionId, LastPress>,
    models: BTreeMap<SessionId, (Press, LastModel)>,
    /// What is to be taken out of the queues of the engines, by its chat.
    left: BTreeMap<SessionId, Left>,
    /// The chats with a request to sum them up that may wait in the queue of an engine still, and whose that is.
    pub(crate) summaries: BTreeMap<SessionId, Whose>,
    /// The messages an engine had in these chats that were nobody's as far as this could be read, and are drafts since:
    /// what is read later brings none of them once more.
    pub(crate) given_back: BTreeMap<MessageId, SessionId>,
    /// What was called by its name in the messages that commands made, the oldest first.
    pub(crate) called: Vec<KeptCall>,
    /// The turns the user stopped, the oldest first.
    pub(crate) stopped: Vec<StoppedTurn>,
    /// The chats that have their name from here and that no engine has named yet. The disk has those of them the user has
    /// [words in](Self::unproven_with_words): no other list would have them.
    pub(crate) unproven: BTreeMap<SessionId, Unproven>,
    /// Chats that were deleted. What comes back there is for the window that still shows one, and not for the disk.
    deleted: BTreeSet<SessionId>,
}

#[derive(Default, Serialize, Deserialize)]
struct Document {
    v: u32,
    #[serde(default)]
    pressed: Press,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    drafts: BTreeMap<DraftId, KeptDraft>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    writing: Vec<CommentWriting>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    outgoing: Vec<PersistedOutgoing>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    commands: BTreeMap<MessageId, CommandSent>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    goes_on: BTreeMap<MessageId, GoesOn>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    last: BTreeMap<SessionId, LastPress>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    models: BTreeMap<SessionId, (Press, LastModel)>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    left: BTreeMap<SessionId, Left>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    summaries: BTreeMap<SessionId, Whose>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    given_back: BTreeMap<MessageId, SessionId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    called: Vec<KeptCall>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    stopped: Vec<StoppedTurn>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    unproven: BTreeMap<SessionId, Unproven>,
}

#[cfg(test)]
impl UnsentTexts {
    /// The kinds of things of which nothing is in here. Whoever gives it another kind names that here as well.
    pub(crate) fn lacks(&self) -> Vec<&'static str> {
        let Self {
            pressed,
            drafts,
            writing,
            outgoing,
            commands,
            goes_on,
            last,
            models,
            left,
            summaries,
            given_back,
            called,
            stopped,
            unproven,
            deleted: _,
        } = self;
        let mut has = BTreeMap::from([
            ("pressed", *pressed != Press::default()),
            ("writing", !writing.is_empty()),
            ("outgoing", !outgoing.is_empty()),
            ("commands", !commands.is_empty()),
            ("goes on", !goes_on.is_empty()),
            ("last", !last.is_empty()),
            ("models", !models.is_empty()),
            ("left", !left.is_empty()),
            ("summaries", !summaries.is_empty()),
            ("given back", !given_back.is_empty()),
            ("called", !called.is_empty()),
            ("stopped", !stopped.is_empty()),
            ("unproven", !unproven.is_empty()),
        ]);
        for KeptDraft { after, waits, is_left, is_beneath, written, .. } in drafts.values() {
            let Written { draft, comments, tier, pick, back, unclear, before_edit } = written;
            let Draft {
                text,
                attachments,
                agent,
                agent_of,
                model,
                variant,
                mentions,
                revisions,
                named: _,
                made_of,
                awaits_files_of,
            } = draft;
            for (kind, is_there) in [
                ("draft: after", after.is_some()),
                ("draft: waits", waits.is_some()),
                ("draft: left", *is_left),
                ("draft: beneath", *is_beneath),
                ("draft: text", !text.is_empty()),
                ("draft: attachments", !attachments.is_empty()),
                ("draft: agent", agent.is_some()),
                ("draft: agent of", agent_of.is_some()),
                ("draft: model", model.is_some()),
                ("draft: variant", variant.is_some()),
                ("draft: mentions", !mentions.is_empty()),
                ("draft: revisions", !revisions.is_empty()),
                ("draft: made of", made_of.is_some()),
                ("draft: awaits files of", !awaits_files_of.is_empty()),
                ("draft: comments", !comments.is_empty()),
                ("draft: tier", tier.is_some()),
                ("draft: pick", pick.is_some()),
                ("draft: back", !back.is_empty()),
                ("draft: unclear", !unclear.is_empty()),
                ("draft: before an edit", before_edit.is_some()),
            ] {
                *has.entry(kind).or_default() |= is_there;
            }
        }
        has.into_iter().filter(|(_, is_there)| !is_there).map(|(kind, _)| kind).collect()
    }
}

impl UnsentTexts {
    /// What the document `bytes` keeps; `None` when they are no document of this build.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let read = serde_json::from_slice(bytes).ok().filter(|document: &Document| document.v == VERSION);
        let mut document = read?;
        document.drafts.retain(|_, kept| !kept.written.is_blank());
        let outgoing = document.outgoing.into_iter().map(|rec| (rec.submission.message_id.clone(), rec));
        Some(Self {
            pressed: document.pressed,
            drafts: document.drafts,
            writing: document.writing,
            outgoing: outgoing.collect(),
            commands: document.commands,
            goes_on: document.goes_on,
            last: document.last,
            models: document.models,
            left: document.left,
            called: document.called,
            stopped: document.stopped,
            summaries: document.summaries,
            given_back: document.given_back,
            unproven: document.unproven,
            deleted: BTreeSet::new(),
        })
    }

    /// Those of the chats no engine has named that something the user wrote hangs on: a draft with whatever is attached to
    /// it, a comment that is being written, a message on its way, or a command. One that has nothing is let go.
    fn unproven_with_words(&self) -> BTreeMap<SessionId, Unproven> {
        let sent = self.outgoing.values().chain(self.commands.values().filter_map(|of| of.said.as_deref()));
        let written =
            self.drafts.values().map(|kept| &kept.key).chain(self.writing.iter().map(|writing| &writing.draft));
        let of: BTreeSet<_> =
            written.chain(sent.map(|sent| &sent.key)).filter_map(|key| key.session.as_ref()).collect();
        let unproven = self.unproven.iter().filter(|(chat, _)| of.contains(chat) && !self.deleted.contains(chat));
        unproven.map(|(chat, named)| (chat.clone(), named.clone())).collect()
    }

    pub fn encode(&self) -> Vec<u8> {
        let is_there = |chat: &Option<SessionId>| chat.as_ref().is_none_or(|chat| !self.deleted.contains(chat));
        let drafts = self.drafts.iter().filter(|(_, kept)| is_there(&kept.key.session));
        let drafts = drafts.map(|(id, kept)| (*id, kept.clone())).collect();
        let outgoing = self.outgoing.values();
        let outgoing = outgoing.filter(|rec| is_there(&rec.key.session) && is_there(&rec.submission.session_id));
        let (mut last, mut models, mut commands) = (self.last.clone(), self.models.clone(), self.commands.clone());
        last.retain(|chat, _| !self.deleted.contains(chat));
        models.retain(|chat, _| !self.deleted.contains(chat));
        commands.retain(|_, of| !self.deleted.contains(&of.chat));
        let (pressed, outgoing, goes_on) = (self.pressed, outgoing.cloned().collect(), self.goes_on.clone());
        let (writing, mut left) = (self.writing.clone(), self.left.clone());
        let (mut summaries, given_back) = (self.summaries.clone(), self.given_back.clone());
        left.retain(|chat, _| !self.deleted.contains(chat));
        summaries.retain(|chat, _| !self.deleted.contains(chat));
        let called = self.called.iter().filter(|call| !self.deleted.contains(&call.chat)).cloned().collect();
        let stopped = self.stopped.iter().filter(|turn| !self.deleted.contains(&turn.chat)).cloned().collect();
        let document = Document {
            v: VERSION,
            pressed,
            drafts,
            writing,
            outgoing,
            commands,
            goes_on,
            last,
            models,
            left,
            called,
            stopped,
            summaries,
            given_back,
            unproven: self.unproven_with_words(),
        };
        serde_json::to_vec(&document).unwrap_or_default()
    }

    /// The user presses send now, which is after every press before it.
    pub(crate) const fn next_press(&mut self) -> Press {
        self.pressed.0 += 1;
        self.pressed
    }

    pub(crate) const fn pressed_last(&self) -> Press {
        self.pressed
    }

    /// The next press is after `last` as well.
    pub(crate) fn goes_on_from(&mut self, last: Press) {
        self.pressed = self.pressed.max(last);
    }

    /// The presses the drafts know, and the last one.
    pub(crate) fn presses_mut(&mut self) -> impl Iterator<Item = &mut Press> {
        let of_drafts = self.drafts.values_mut().flat_map(|kept| {
            kept.after.iter_mut().chain(kept.written.unclear.iter_mut().map(|sent| &mut sent.pressed))
        });
        of_drafts.chain([&mut self.pressed])
    }

    /// What was typed last in `chat` (`None` = a new one) and is not sent.
    pub fn of(&self, chat: Option<&SessionId>) -> Option<&str> {
        let of_chat = self.drafts.values().filter(|kept| kept.key.session.as_ref() == chat);
        let written = of_chat.filter(|kept| !kept.written.draft.text.is_empty());
        written.max_by_key(|kept| kept.typed).map(|kept| kept.written.draft.text.as_str())
    }

    /// The messages nobody knows the outcome of that came back into a draft, wherever that is, and whose they are.
    pub(crate) fn unknown_in_drafts(&self) -> impl Iterator<Item = (&Whose, &PromptSubmissionSnapshot)> {
        let back = self.drafts.values().flat_map(|kept| &kept.written.unclear);
        back.filter(|sent| sent.refused.is_none()).map(|sent| (&sent.whose, &sent.submission))
    }

    /// Whose each of the messages in the drafts that went out is, and each request to sum a chat up.
    pub(crate) fn whose_mut(&mut self) -> impl Iterator<Item = &mut Whose> {
        let back = self.drafts.values_mut().flat_map(|kept| &mut kept.written.unclear).map(|sent| &mut sent.whose);
        back.chain(self.summaries.values_mut())
    }

    /// What is to be taken out of the queue of `chat`, as the disk has it.
    pub(crate) fn left_in(&self, chat: &SessionId) -> Option<&Left> {
        self.left.get(chat)
    }

    /// No engine has the messages `gone`: what came back of them into a draft is that of none any more.
    pub(crate) fn are_known_to_be_nowhere(&mut self, gone: &[MessageId]) {
        for kept in self.drafts.values_mut() {
            kept.written.unclear.retain(|sent| !gone.contains(&sent.submission.message_id));
        }
    }

    /// The draft the message `gone` came back into is one without it.
    pub(crate) fn loses(&mut self, gone: &MessageId) {
        self.drafts.retain(|_, kept| kept.is_left_without(&BTreeSet::from([gone.clone()])));
    }

    /// Every message in it that was sent, as it went out: those on their way, and those a draft has of which nobody knows
    /// the outcome.
    pub(crate) fn sent(&self) -> impl Iterator<Item = Unclear> {
        let on_their_way = self.outgoing.values().map(|rec| Unclear::of(rec.clone().into_record().to_prepared()));
        let back = self.drafts.values().flat_map(|kept| &kept.written.unclear);
        on_their_way.chain(back.cloned().map(Unclear::from))
    }

    /// Where the draft is that is the message `id` and nothing else, unchanged since that came back.
    pub(crate) fn untouched(&self, id: &MessageId) -> Option<&DraftKey> {
        let is_it = |kept: &&KeptDraft| kept.written.draft.made_of.as_ref() == Some(id);
        self.drafts.values().find(is_it).map(|kept| &kept.key)
    }

    /// The draft that is the message `id` and nothing else is none any more.
    pub(crate) fn is_replaced(&mut self, id: &MessageId) {
        self.drafts.retain(|_, kept| kept.written.draft.made_of.as_ref() != Some(id));
    }

    /// Whether one of the drafts waits for the files of the message `id`.
    pub(crate) fn drafts_await_files_of(&self, id: &MessageId) -> bool {
        self.drafts.values().any(|kept| kept.written.draft.awaits_files_of.contains(id))
    }

    /// The message `sent` is known by now as the draft `confirmed` it was sent from: its files come into those drafts that
    /// wait for them and that no composer has.
    pub(crate) fn files_come(&mut self, sent: &PromptSubmissionSnapshot, confirmed: &Draft) {
        let id = &sent.message_id;
        for kept in self.drafts.values_mut().filter(|kept| kept.written.draft.awaits_files_of.contains(id)) {
            kept.written.draft.files_come(id, confirmed);
            for before in kept.written.unclear.iter_mut().filter(|before| before.submission.message_id == *id) {
                (before.submission, before.draft) = (sent.clone(), confirmed.clone());
            }
            kept.revision += 1;
        }
    }

    /// Whether the message `id` is among those on their way.
    pub fn has_outgoing(&self, id: &MessageId) -> bool {
        self.outgoing.contains_key(id)
    }

    /// The draft of `composer`, if that shows it as it is now.
    fn shown_in(&self, composer: &Composer) -> Option<DraftId> {
        composer.id.filter(|id| self.drafts.get(id).is_some_and(|kept| kept.revision == composer.revision))
    }

    /// Whatever is in the composer of `from`, or waits for it, does so in that of `to`.
    fn moved(&mut self, from: &DraftKey, to: &DraftKey) {
        self.drafts.values_mut().filter(|kept| &kept.key == from).for_each(|kept| kept.key.clone_from(to));
    }

    /// The messages that came back and wait for the composer of `key`.
    pub(crate) fn waiting_for<'a>(&'a self, key: &'a DraftKey) -> impl Iterator<Item = &'a Draft> {
        self.drafts
            .values()
            .filter(move |kept| kept.waits.is_some() && &kept.key == key)
            .map(|kept| &kept.written.draft)
    }

    /// `window` is closed, and what was set aside there is in none that is open.
    /// What was in the composer before the edit `aside`, as far as it is there still.
    pub(crate) fn before(&self, aside: &Aside) -> Option<&Written> {
        self.drafts.get(&aside.before?).map(|kept| &kept.written)
    }

    /// The composer that had the draft `id` before a message was edited there.
    fn edited_over(&self, id: DraftId) -> Option<&DraftKey> {
        let is_edited = |kept: &&KeptDraft| kept.written.before_edit.as_ref().is_some_and(|of| of.before == Some(id));
        self.drafts.values().find(is_edited).map(|kept| &kept.key)
    }

    pub(crate) fn leaves_beside(&mut self, window: WindowId) {
        let beside = self.drafts.values_mut().filter(|kept| kept.waits.is_some() && kept.key.window == window);
        beside.for_each(|kept| kept.is_left = true);
    }

    /// `chat` was deleted: nothing of it is on the disk any more.
    pub(crate) fn forget(&mut self, chat: SessionId) {
        self.deleted.insert(chat);
    }
}

/// Which chats a window showed since the kept texts are known.
#[derive(Clone, Debug, Default)]
pub(crate) struct ShownChats {
    /// The texts of earlier runs were read.
    is_read: bool,
    shown: BTreeSet<DraftKey>,
}

impl ShownChats {
    pub(crate) fn discarded(&mut self, key: &DraftKey) {
        self.shown.remove(key);
    }

    /// A draft among those `of` names whose window showed its chat.
    pub(crate) fn find(&self, of: impl Fn(&DraftKey) -> bool) -> Option<&DraftKey> {
        self.shown.iter().find(|key| of(key))
    }
}

/// Which draft a composer has.
#[derive(Clone, Debug, Default)]
struct Composer {
    /// `None` while it is blank.
    id: Option<DraftId>,
    /// The revision it shows. Another window that has the same draft may have gone on with it since.
    revision: u64,
    typed: u64,
    /// The draft as it was kept last.
    was: Written,
}

/// The composers, and which of them was typed in last.
#[derive(Clone, Debug, Default)]
pub(crate) struct TypedTexts {
    /// The last number that was given, to a draft or to what was typed.
    last: u64,
    composers: BTreeMap<DraftKey, Composer>,
}

impl TypedTexts {
    /// The user typed what is in the draft of `key`.
    pub(crate) fn typed(&mut self, key: &DraftKey) {
        self.last += 1;
        self.composers.entry(key.clone()).or_default().typed = self.last;
    }

    /// There is a composer `key`.
    pub(crate) fn given(&mut self, key: DraftKey) {
        self.composers.entry(key).or_default();
    }

    /// The draft of `from` is that of `to` now, where nothing was written.
    pub(crate) fn moved(&mut self, from: &DraftKey, to: &DraftKey, kept: &mut UnsentTexts) {
        kept.moved(from, to);
        if let Some(composer) = self.composers.remove(from) {
            self.becomes(to, composer, kept);
        }
    }

    /// The composer of `key` is `composer` now. What was chosen in the one before is chosen in this one.
    fn becomes(&mut self, key: &DraftKey, composer: Composer, kept: &mut UnsentTexts) {
        let before = self.composers.insert(key.clone(), composer);
        before.and_then(|before| kept.shown_in(&before)).map(|id| kept.drafts.remove(&id));
    }

    pub(crate) fn discarded(&mut self, key: &DraftKey) {
        self.composers.remove(key);
    }

    /// The draft among those `of` names that was typed in last.
    pub(crate) fn last_typed(&self, of: impl Fn(&DraftKey) -> bool) -> Option<&DraftKey> {
        let typed = self.composers.iter().filter(|(key, _)| of(key));
        typed.max_by_key(|(_, composer)| composer.typed).map(|(key, _)| key)
    }

    /// The number of the text in the draft of `key`, if there is one.
    pub(crate) fn of(&self, key: &DraftKey) -> Option<u64> {
        self.composers.get(key).map(|composer| composer.typed)
    }

    /// The numbers of this run are higher than `last`, the last one of the run before.
    fn go_on_from(&mut self, last: u64, kept: &mut UnsentTexts) {
        self.last += last;
        for composer in self.composers.values_mut() {
            composer.typed += last;
            composer.id = composer.id.map(|DraftId(id)| DraftId(id + last));
            composer.was.before_edit.iter_mut().for_each(|aside| aside.goes_on_from(last));
        }
        let drafts = std::mem::take(&mut kept.drafts).into_iter();
        let later = |(DraftId(id), mut draft): (DraftId, KeptDraft)| {
            draft.typed += last;
            draft.written.before_edit.iter_mut().for_each(|aside| aside.goes_on_from(last));
            (DraftId(id + last), draft)
        };
        kept.drafts = drafts.map(later).collect();
    }

    /// `now` is all there is of the draft of `key`. Every change of any part of any draft gets to the disk here and
    /// nowhere else. A draft that was sent or emptied is none any more; what is chosen then is of the next one.
    fn keep(&mut self, key: &DraftKey, now: Written, after: Option<Press>, kept: &mut UnsentTexts) {
        if now.is_blank() && !self.composers.contains_key(key) {
            return;
        }
        let composer = self.composers.entry(key.clone()).or_default();
        // What became of the messages in it is no part of what the user has there.
        composer.was.unclear.clone_from(&now.unclear);
        if composer.was == now {
            if let Some(draft) = kept.shown_in(composer).and_then(|id| kept.drafts.get_mut(&id)) {
                (draft.after, draft.written.unclear) = (after, now.unclear);
            }
            return;
        }
        let mut shown = kept.shown_in(composer);
        if now.is_choice() || composer.was.has_content() && !now.has_content() {
            shown.take().map(|id| kept.drafts.remove(&id));
        }
        composer.was.clone_from(&now);
        if now.is_choice() {
            composer.id = None;
            return;
        }
        let id = shown.unwrap_or_else(|| {
            self.last += 1;
            DraftId(self.last)
        });
        composer.id = Some(id);
        composer.revision += 1;
        let Composer { revision, typed, .. } = *composer;
        let (key, waits, is_left, is_beneath) = (key.clone(), None, false, false);
        kept.drafts.insert(id, KeptDraft { revision, key, typed, after, waits, is_left, is_beneath, written: now });
    }

    /// The other composers that show the draft of `key`.
    fn shown_too(&self, key: &DraftKey, kept: &UnsentTexts) -> Vec<DraftKey> {
        let Some(id) = self.composers.get(key).and_then(|composer| kept.shown_in(composer)) else { return Vec::new() };
        let others = self.composers.iter().filter(|(of, composer)| *of != key && kept.shown_in(composer) == Some(id));
        others.map(|(of, _)| of.clone()).collect()
    }

    /// The composer of `key` is empty, and what it had a draft of its own that only another window shows still.
    fn makes_room(&mut self, key: &DraftKey, kept: &mut UnsentTexts) -> Option<DraftId> {
        let others = self.shown_too(key, kept);
        let composer = self.composers.get_mut(key)?;
        let shown = kept.shown_in(composer);
        (composer.id, composer.was) = (None, Written::default());
        if let Some(draft) = shown.and_then(|id| kept.drafts.get_mut(&id)) {
            draft.is_beneath = others.is_empty();
            draft.key.clone_from(others.last().unwrap_or(key));
        }
        shown
    }

    /// [`Self::keep`] when the user changed the draft of `key`. One that another window shows as well, or had before a
    /// message was edited there, stays there as it is, and this window has one of its own from then on: two contents
    /// are two drafts.
    fn keep_as_changed(&mut self, key: &DraftKey, now: Written, after: Option<Press>, kept: &mut UnsentTexts) {
        let others = self.shown_too(key, kept);
        let is_same = |composer: &Composer| composer.was.is_but_for_its_model(&now);
        if let Some(composer) = self.composers.get_mut(key).filter(|composer| !is_same(composer))
            && let Some(id) = composer.id
            && let Some(other) = others.last().or_else(|| kept.edited_over(id)).cloned()
        {
            composer.id = None;
            if let Some(draft) = kept.drafts.get_mut(&id) {
                (draft.key, draft.is_beneath) = (other, others.is_empty());
            }
        }
        self.keep(key, now, after, kept);
    }

    /// [`Self::keep`] when something was heard of the messages of the draft of `key`. It is one draft all the same in
    /// every window that has it, which are returned; a window that shows what a draft was before goes on showing that.
    fn keep_as_heard(
        &mut self,
        key: &DraftKey,
        now: Written,
        after: Option<Press>,
        kept: &mut UnsentTexts,
    ) -> Vec<DraftKey> {
        let had = self.composers.get(key).map(|composer| (composer.id, composer.revision)).unwrap_or_default();
        if let Some(composer) = self.composers.get_mut(key).filter(|_| had.0.is_some())
            && kept.shown_in(composer).is_none()
        {
            composer.was = now;
            return Vec::new();
        }
        self.keep(key, now, after, kept);
        let Some(Composer { id, revision, was, .. }) = self.composers.get(key).cloned() else { return Vec::new() };
        let is_same = |of: &Composer| had.0.is_some() && (of.id, of.revision) == had && had != (id, revision);
        let same = self.composers.iter_mut().filter(|(_, of)| is_same(of));
        let follows = same.map(|(key, of)| {
            (of.id, of.revision, of.was) = (id, revision, was.clone());
            key.clone()
        });
        follows.collect()
    }
}

/// `value` is what `of` has for `key` now.
fn set<V>(of: &mut BTreeMap<DraftKey, V>, key: &DraftKey, value: Option<V>) {
    match value {
        Some(value) => drop(of.insert(key.clone(), value)),
        None => drop(of.remove(key)),
    }
}

impl Snapshot {
    /// Has the messages on their way on the disk as they are, and takes those that arrived, or that the user does
    /// not want any more, out of the drafts.
    pub(crate) fn sync_outgoing_to_unsent(&mut self) {
        let is_of_none = |rec: &OutgoingRecord| {
            let session = rec.submission.session_id.as_ref().or(rec.key.session.as_ref());
            session.is_some_and(|session| self.is_gone(session))
        };
        let outgoing = self.outgoing.iter().filter(|(_, rec)| !is_of_none(rec));
        let outgoing = outgoing.map(|(id, rec)| (id.clone(), PersistedOutgoing::from_record(rec))).collect();
        let mut drafts = std::mem::take(&mut self.unsent.drafts);
        drafts.retain(|_, kept| {
            let over = self.over_in(&kept.written.back);
            kept.is_left_without(&over)
        });
        (self.unsent.drafts, self.unsent.outgoing) = (drafts, outgoing);
        let left = self.engines.left.iter().map(|(chat, left)| (chat.clone(), left.unasked()));
        self.unsent.left = left.collect();
        // A command is known for as long as something of it is: it may still make something, or it did.
        let unclear = self.unsent.drafts.values().flat_map(|kept| &kept.written.unclear).map(|sent| &sent.submission);
        let repeated = self.outgoing.values().flat_map(|rec| &rec.unclear);
        let repeated = repeated.chain(self.submissions.values().flat_map(|sent| &sent.unclear));
        let unclear = unclear.chain(repeated.map(|sent| &sent.submission));
        let unclear: BTreeSet<MessageId> = unclear.map(|sent| sent.message_id.clone()).collect();
        let is_there = |id: &MessageId| {
            self.outgoing.contains_key(id) || self.submissions.contains_key(id) || unclear.contains(id)
        };
        let is_last = |id: &MessageId| self.last_press.values().any(|last| last.message == *id);
        let mut goes_on = std::mem::take(&mut self.goes_on);
        goes_on.retain(|id, _| is_there(id) || is_last(id));
        let mut commands = std::mem::take(&mut self.commands);
        commands.retain(|id, of| is_there(id) || self.is_admitted(id) || of.said.is_some());
        let is_open = |(id, of): &(&MessageId, &CommandSent)| {
            (!self.is_admitted(id) || of.said.is_some()) && !self.is_gone(&of.chat)
        };
        self.unsent.commands = commands.iter().filter(is_open).map(|(id, of)| (id.clone(), of.clone())).collect();
        self.commands = commands;
        let unclear = self.unsent.drafts.values().flat_map(|kept| &kept.written.unclear);
        let unclear = unclear.map(|sent| &sent.submission);
        let unknown = self.unsent.outgoing.values().map(|rec| &rec.submission).chain(unclear);
        let chats: BTreeSet<_> = unknown.filter_map(|sent| sent.session_id.as_ref()).collect();
        let says_nothing = |last: &LastPress| goes_on.contains_key(&last.message);
        let is_wanted =
            |chat: &SessionId, last: &LastPress| chats.contains(chat) || says_nothing(last) || last.is_unheard;
        let last = self.last_press.iter().filter(|(chat, last)| is_wanted(chat, last));
        self.unsent.last = last.map(|(chat, press)| (chat.clone(), press.clone())).collect();
        let model = |chat: &SessionId| Some((chat.clone(), self.last_models.get(chat)?.clone()));
        self.unsent.models = self.unsent.last.keys().filter_map(model).collect();
        (self.unsent.goes_on, self.goes_on) = (goes_on.clone(), goes_on);
        // It may be there again after all.
        self.unsent.deleted.retain(|chat| self.gone.contains(chat));
    }

    /// The messages that are over in the draft `back` came back into: they arrived, or it is that message which the user
    /// does not want any more. One that was made of that message is another one, and whole.
    fn over_in(&self, back: &[PersistedRepeated]) -> BTreeSet<MessageId> {
        let is_removed = |id: &MessageId| self.outgoing.get(id).is_some_and(|rec| rec.wish == OutgoingWish::Drop);
        let own = back.last().map(|own| &own.message).filter(|own| is_removed(own));
        let arrived = back.iter().map(|repeated| &repeated.message).filter(|id| self.stays_there(id));
        arrived.chain(own).cloned().collect()
    }

    /// Whether the message `id` arrived and is not on its way out of the engine again.
    pub(crate) fn stays_there(&self, id: &MessageId) -> bool {
        self.is_admitted(id) && !self.outgoing.get(id).is_some_and(|rec| self.may_be_out(rec))
    }

    /// `id` is not sent any more, also when an engine that is gone said that it has it.
    pub(crate) fn is_with_no_engine(&mut self, id: &MessageId) {
        self.admitted.values_mut().for_each(|messages| messages.retain(|message| message != id));
        self.sent_files.remove(id);
    }

    /// Whether no engine may have `rec` any more: it is on its way out, or that engine is gone.
    pub(crate) fn may_be_out(&self, rec: &OutgoingRecord) -> bool {
        rec.is_taken_out() || rec.place.engine().is_some_and(|engine| self.engines.is_gone(engine))
    }

    /// [`Self::keep_unsent_with_back`] by who does not know what came back into the draft: the same as before for as
    /// long as its text is. Returns the other windows that had that draft.
    pub(crate) fn keep_unsent(&mut self, key: &DraftKey, typed: &mut TypedTexts) -> Vec<DraftKey> {
        let text = self.drafts.get(key).map_or("", |draft| draft.text.as_str());
        let known = typed.composers.get(key).filter(|composer| composer.was.draft.text == text);
        let back = known.map(|composer| composer.was.back.clone()).unwrap_or_default();
        let back: Vec<Repeated> = back.into_iter().map(Repeated::from).collect();
        self.keep_unsent_with_back(key, &back, typed)
    }

    /// The draft of `key`, into which `back` came back, is what the disk is to have since a message was sent or
    /// something was heard of one. What the user does to a draft [`SessionService::keep_draft`] keeps.
    pub(crate) fn keep_unsent_with_back(
        &mut self,
        key: &DraftKey,
        back: &[Repeated],
        typed: &mut TypedTexts,
    ) -> Vec<DraftKey> {
        let now = self.written(key, back);
        if !self.may_keep(key, &now) {
            return Vec::new();
        }
        let after = self.last_pressed(key);
        let was = typed.composers.get(key).map(|composer| composer.was.clone()).unwrap_or_default();
        let is_over = !self.over_in(&was.back).is_empty();
        if was.has_content() && !now.has_content() && !is_over {
            // It was sent, with all that was chosen in it, from every window that had it.
            let same = typed.shown_too(key, &self.unsent);
            typed.keep(key, now, after, &mut self.unsent);
            for of in &same {
                typed.keep(of, Written::default(), after, &mut self.unsent);
                self.shows(of, Written::default());
            }
            return same;
        }
        let loses_words = is_over || was.back.iter().any(|repeated| !now.back.contains(repeated));
        let same = typed.keep_as_heard(key, now.clone(), after, &mut self.unsent);
        // Whoever takes the words of a message out does so in each of them.
        same.iter().filter(|_| !loses_words).for_each(|of| self.shows(of, now.clone()));
        same
    }

    /// A chat that is gone gets no new draft.
    fn may_keep(&self, key: &DraftKey, now: &Written) -> bool {
        now.is_blank() || !key.session.as_ref().is_some_and(|session| self.is_gone(session))
    }

    /// `now` is what was written and chosen in the composer of `key`.
    fn shows(&mut self, key: &DraftKey, now: Written) {
        let Written { draft, comments, tier, pick, .. } = now;
        set(&mut self.drafts, key, (draft != Draft::default()).then_some(draft));
        set(&mut self.comments, key, (!comments.is_empty()).then_some(comments));
        set(&mut self.chosen_tiers, key, tier);
        set(&mut self.picked_models, key, pick);
    }

    /// All there is of the draft of `key` now, into which `back` came back.
    fn written(&self, key: &DraftKey, back: &[Repeated]) -> Written {
        let mut draft = self.drafts.get(key).cloned().unwrap_or_default();
        let mentions = mentioned_in(&draft.text, &draft.mentions).into_iter().map(|(_, mention)| mention.clone());
        draft.mentions = mentions.collect();
        let aside = self.aside.get(key).filter(|aside| self.unsent.before(aside).is_some());
        Written {
            draft,
            comments: self.comments_of(key).to_vec(),
            tier: self.chosen_tiers.get(key).copied(),
            pick: self.picked_models.get(key).cloned(),
            back: back.iter().map(PersistedRepeated::from).collect(),
            unclear: self.unclear_of(back),
            before_edit: aside.map(|aside| Aside { is_undone: true, ..aside.clone() }),
        }
    }

    /// Those of the messages that came `back` that went out before, or are on their way out of an engine.
    fn unclear_of(&self, back: &[Repeated]) -> Vec<PersistedUnclear> {
        let of = |repeated: &Repeated| {
            let Some(sent) = self.submissions.get(&repeated.message) else {
                let rec = self.outgoing.get(&repeated.message).filter(|rec| self.may_be_out(rec))?;
                return Some(PersistedUnclear::from(&Unclear::of(rec.to_prepared())));
            };
            let refused = match sent.state {
                SubmissionState::Rejected { error } if !sent.is_unknown() => Some(error),
                _ => None,
            };
            let had = || PersistedUnclear::from(&Unclear::of(PreparedPrompt::again(sent)));
            (!sent.is_on_its_way()).then(|| PersistedUnclear { refused, ..had() })
        };
        back.iter().filter_map(of).collect()
    }

    /// The last press in the chat of `key`, whoever sent something there.
    fn last_pressed(&self, key: &DraftKey) -> Option<Press> {
        let session = key.session.as_ref();
        let is_here = |rec: &OutgoingRecord| {
            &rec.key == key || session.is_some() && rec.submission.session_id.as_ref() == session
        };
        let sent = self.outgoing.values().filter(|rec| is_here(rec)).map(|rec| rec.pressed);
        let admitted = session.and_then(|session| self.admitted.get(session)).into_iter().flatten();
        let known = session.and_then(|session| self.last_agents.get(session)).map(|(since, _)| *since);
        let last = session.and_then(|session| self.last_press.get(session)).map(|last| last.pressed);
        sent.chain(admitted.map(|sent| self.press_of(sent))).chain(known).chain(last).max()
    }

    /// Whether the message `message` came back while something newer was written, or one that repeats it did. It is a
    /// draft of its own then and in no composer.
    pub(crate) fn is_aside(&self, message: &MessageId) -> bool {
        let mut asides = self.unsent.drafts.values().filter(|kept| kept.waits.is_some());
        asides.any(|kept| kept.written.back.iter().any(|repeated| &repeated.message == message))
    }

    /// Whether the message `message` came back into a draft that is kept, wherever that is shown.
    pub(crate) fn is_in_a_draft(&self, message: &MessageId) -> bool {
        let mut back = self.unsent.drafts.values().flat_map(|kept| &kept.written.back);
        back.any(|repeated| &repeated.message == message)
    }
}

impl SessionService {
    /// Every draft, every message on its way and every comment being written is, as it is now, what the disk is to have;
    /// the host writes it.
    pub fn keep_drafts(&mut self) {
        let writing = self.snapshot.writing.values().filter(|writing| writing.has_new_words());
        self.snapshot.unsent.writing = writing.cloned().collect();
        for key in self.composers(|_| true) {
            let back = self.back_in(&key);
            self.snapshot.keep_unsent_with_back(&key, &back, &mut self.typed);
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// The user changed the draft of `key`: it is what the disk is to have, with everything in it. Once nothing is
    /// left of what was there, nothing is of the messages it was made of, nor of the model one brought along.
    pub(crate) fn keep_draft(&mut self, key: &DraftKey) {
        let was = self.typed.composers.get(key).map(|composer| &composer.was);
        let had = was.is_some_and(|was| is_seen(&was.draft, &was.comments));
        let Snapshot { drafts, comments, .. } = &mut self.snapshot;
        let comments = comments.get(key).map(Vec::as_slice).unwrap_or_default();
        if had && !drafts.get(key).map_or(!comments.is_empty(), |draft| is_seen(draft, comments)) {
            self.back.remove(key);
            drafts.entry(key.clone()).and_modify(|draft| {
                (draft.model, draft.variant) = (None, None);
                draft.awaits_files_of.clear();
            });
            drafts.retain(|_, draft| *draft != Draft::default());
        }
        let back = self.back_in(key);
        let mut now = self.snapshot.written(key, &back);
        let was = self.typed.composers.get(key).map(|composer| &composer.was);
        if was.is_some_and(|was| was.draft.made_of == now.draft.made_of && !was.tells_the_same(&now)) {
            // Once it was changed it is another message, also when that is undone.
            now.draft.made_of = None;
            self.snapshot.drafts.entry(key.clone()).and_modify(|draft| draft.made_of = None);
            self.snapshot.drafts.retain(|_, draft| *draft != Draft::default());
        }
        if was.is_some_and(|was| was.is_but_for_its_model(&now)) {
            // It is the one it goes out on, and no change to what is there.
            self.snapshot.keep_unsent_with_back(key, &back, &mut self.typed);
        } else if self.snapshot.may_keep(key, &now) {
            let after = self.snapshot.last_pressed(key);
            self.typed.keep_as_changed(key, now, after, &mut self.snapshot.unsent);
        }
    }

    /// The composers `of` names that have anything.
    pub(crate) fn composers(&self, of: impl Fn(&DraftKey) -> bool) -> BTreeSet<DraftKey> {
        let Snapshot { drafts, comments, aside, chosen_tiers, picked_models, .. } = &self.snapshot;
        let written = drafts.keys().chain(comments.keys()).chain(aside.keys());
        let chosen = chosen_tiers.keys().chain(picked_models.keys());
        let kept = self.typed.composers.iter().filter(|(_, composer)| composer.id.is_some()).map(|(key, _)| key);
        written.chain(chosen).chain(kept).filter(|key| of(key)).cloned().collect()
    }

    /// Whether a composer of an open window has the draft `id` as it is now.
    fn is_open(&self, id: DraftId) -> bool {
        let mut open = self.typed.composers.iter().filter(|(key, _)| !self.closed.contains(&key.window));
        open.any(|(_, composer)| self.snapshot.unsent.shown_in(composer) == Some(id))
    }

    /// Whether nothing is written in the composer of `key`.
    pub(crate) fn is_empty(&self, key: &DraftKey) -> bool {
        let draft = self.snapshot.drafts.get(key);
        !self.composing.contains(key)
            && !draft.is_some_and(|draft| has_content(draft, &[]))
            && self.snapshot.comments_of(key).is_empty()
    }

    /// The composer for what came back into that of `key`, if nothing is written and no message edited there: one of
    /// another window only when that of `key` is closed, and none that has a new chat of its own.
    pub(crate) fn free_composer(&self, key: &DraftKey) -> Option<DraftKey> {
        let is_free = |of: &DraftKey| self.is_empty(of) && !self.snapshot.aside.contains_key(of);
        if !self.closed.contains(&key.window) {
            return is_free(key).then(|| key.clone());
        }
        let is_for_it = |of: &&DraftKey| {
            of.session.is_some() && of.session == key.session && !self.closed.contains(&of.window) && is_free(of)
        };
        let free = self.typed.composers.keys().filter(is_for_it);
        free.max_by_key(|of| (of.workspace == key.workspace, self.typed.of(of))).cloned()
    }

    /// A window shows the chat of `key`. The first time, while nothing is written there, it goes on with a draft of
    /// that chat: one no window has or else, but not in a new chat, the one another window has. That is one draft in
    /// two windows until one of them goes on with it. Else a message that is [set aside](beside) there comes into it,
    /// whenever the chat is shown: never because the user has just sent or removed what he wrote.
    pub(crate) fn chat_shown(&mut self, key: &DraftKey) {
        self.typed.given(key.clone());
        self.goes_on_writing(key);
        let is_first = self.shown.is_read && self.shown.shown.insert(key.clone());
        if !self.closed.contains(&key.window) && self.free_composer(key).is_some() {
            let draft = if is_first { self.draft_for(key) } else { None };
            let draft = draft.or_else(|| self.first_beside(key));
            draft.into_iter().for_each(|id| self.take(id, key));
        }
        self.keep_drafts();
    }

    /// The draft for a window that shows the chat of `key` for the first time.
    fn draft_for(&self, key: &DraftKey) -> Option<DraftId> {
        // What was written behind the message that begins a chat goes along with that.
        let begins = |of: &DraftKey| {
            let is_with_an_engine = |rec: &OutgoingRecord| !rec.is_in_draft() && !rec.place.is_here();
            let mut sent = self.snapshot.outgoing.values().filter(|rec| of.session.is_none() && &rec.key == of);
            sent.any(is_with_an_engine)
        };
        let of_chat = self.snapshot.unsent.drafts.iter().filter(|(_, kept)| kept.key.session == key.session);
        let (open, left): (Vec<_>, Vec<_>) = of_chat.partition(|(id, _)| self.is_open(**id));
        let newest = |(id, kept): &(&DraftId, &KeptDraft)| {
            let is_near = kept.key.workspace == key.workspace;
            (!kept.is_left, is_near, kept.typed, **id)
        };
        let is_free = |(id, kept): &(&DraftId, &KeptDraft)| {
            // One that made room for an edit comes with that.
            let is_of_edit = || kept.is_beneath && self.snapshot.unsent.edited_over(**id).is_some();
            kept.waits.is_none() && !begins(&kept.key) && !is_of_edit()
        };
        let left = left.into_iter().filter(is_free).max_by_key(newest);
        let open = open.into_iter().filter(|_| key.session.is_some());
        left.or_else(|| open.max_by_key(newest)).map(|(id, _)| *id)
    }

    /// The draft `id` is in the composer of `to` now, where nothing was written, with all there is of it. What was
    /// chosen there already stays chosen. So does what was chosen in the chat after a message that comes back was
    /// sent.
    pub(crate) fn take(&mut self, id: DraftId, to: &DraftKey) {
        let Some(kept) = self.snapshot.unsent.drafts.get(&id).cloned() else { return };
        let KeptDraft { revision, key: from, typed, after, waits, is_beneath, written, .. } = kept;
        let is_as_sent = waits.is_some();
        if is_as_sent {
            // It comes alone.
            self.is_sent_from(&from, to, |message| written.back.iter().any(|repeated| &repeated.message == message));
        } else if &from != to && self.closed.contains(&from.window) {
            // The composer goes on in this one, with whatever was sent from it or waits for it.
            self.snapshot.unsent.moved(&from, to);
            self.is_sent_from(&from, to, |_| true);
            self.empties(&from);
        }
        if let Some(kept) = self.snapshot.unsent.drafts.get_mut(&id) {
            (kept.key, kept.waits, kept.is_left, kept.is_beneath) = (to.clone(), None, false, false);
        }
        let mut now = written.clone();
        let Draft { agent, agent_of, model, variant, .. } = self.snapshot.drafts.get(to).cloned().unwrap_or_default();
        if agent.is_some() {
            (now.draft.agent, now.draft.agent_of) = (agent, agent_of);
        }
        if model.is_some() {
            (now.draft.model, now.draft.variant) = (model, variant);
        }
        // What was chosen in one that made room for an edit was so before that was sent, too.
        let is_newest = !is_as_sent && !is_beneath;
        let is_chosen = is_newest || self.snapshot.last_pressed(to) <= after;
        now.tier = self.snapshot.chosen_tiers.get(to).copied().or(now.tier.filter(|_| is_chosen));
        now.pick = self.snapshot.picked_models.get(to).cloned().or(now.pick.filter(|_| is_chosen));
        if let Some(aside) = now.before_edit.take() {
            self.snapshot.aside.insert(to.clone(), aside);
        }
        let back: Vec<Repeated> = now.back.iter().cloned().map(Repeated::from).collect();
        set(&mut self.back, to, (!back.is_empty()).then_some(back));
        self.snapshot.shows(to, now);
        let typed = typed.max(self.typed.of(to).unwrap_or_default());
        let composer = Composer { id: Some(id), revision, typed, was: written };
        self.typed.becomes(to, composer, &mut self.snapshot.unsent);
        self.keep_draft(to);
        self.files_go_along(&from, to);
    }

    /// What is in the composer of `key` makes room there for a message that is edited: it is a draft all the same.
    pub(crate) fn makes_room_for_edit(&mut self, key: &DraftKey) -> Option<DraftId> {
        self.keep_draft(key);
        let back = self.back.remove(key).unwrap_or_default();
        let written = self.snapshot.written(key, &back);
        let shown = self.typed.makes_room(key, &mut self.snapshot.unsent);
        if !written.has_content() {
            return None;
        }
        // One that another window changed since is none this one shows.
        let id = shown.unwrap_or_else(|| {
            self.typed.last += 1;
            let (after, typed) = (self.snapshot.last_pressed(key), self.typed.last);
            let key = key.clone();
            let kept =
                KeptDraft { revision: 1, key, typed, after, waits: None, is_left: false, is_beneath: true, written };
            self.snapshot.unsent.drafts.insert(DraftId(typed), kept);
            DraftId(typed)
        });
        Some(id)
    }

    /// The composer of `key`, where something was written since the edit began, has the words of the draft `id` in front
    /// of that. It is none of its own any more, unless another window has it. Returns what is in it.
    pub(crate) fn joins(&mut self, id: DraftId) -> Option<Written> {
        let is_shown = |composer: &Composer| self.snapshot.unsent.shown_in(composer) == Some(id);
        let mut edits = self.snapshot.aside.values();
        if self.typed.composers.values().any(is_shown) || edits.any(|aside| aside.before == Some(id)) {
            return self.snapshot.unsent.drafts.get(&id).map(|kept| kept.written.clone());
        }
        self.snapshot.unsent.drafts.remove(&id).map(|kept| kept.written)
    }

    /// The messages `of` names that were sent from the composer of `from` are of that of `to` now.
    fn is_sent_from(&mut self, from: &DraftKey, to: &DraftKey, of: impl Fn(&MessageId) -> bool) {
        let sent = self.snapshot.submissions.iter_mut().map(|(id, sent)| (id, &mut sent.key));
        let keys = sent.chain(self.snapshot.outgoing.iter_mut().map(|(id, rec)| (id, &mut rec.key)));
        keys.filter(|(id, key)| *key == from && of(id)).for_each(|(_, key)| key.clone_from(to));
        if from != to && self.snapshot.latest.get(from).is_some_and(of) {
            let latest = self.snapshot.latest.remove(from);
            latest.map(|latest| self.snapshot.latest.entry(to.clone()).or_insert(latest));
        }
    }

    /// The composer of `key` is none any more. What it had is among the drafts.
    pub(crate) fn empties(&mut self, key: &DraftKey) {
        self.snapshot.drafts.remove(key);
        self.snapshot.clear_comments(key);
        self.snapshot.chosen_tiers.remove(key);
        self.snapshot.picked_models.remove(key);
        self.snapshot.aside.remove(key);
        self.typed.discarded(key);
        self.shown.discarded(key);
        self.back.remove(key);
        self.composing.remove(key);
    }

    /// The draft of `key`, whose window is closed, stays in the window that has it as well.
    pub(crate) fn leaves_draft(&mut self, key: &DraftKey) {
        let is_open = |of: &DraftKey| of.session == key.session && !self.closed.contains(&of.window);
        let composer = self.typed.composers.get(key);
        let Some(id) = composer.and_then(|composer| self.snapshot.unsent.shown_in(composer)) else { return };
        let has_it = |of: &DraftKey| self.snapshot.unsent.shown_in(&self.typed.composers[of]) == Some(id);
        let other = self.typed.last_typed(|of| is_open(of) && has_it(of)).cloned();
        let is_edited_over = self.snapshot.unsent.edited_over(id).is_some();
        let drafts = &mut self.snapshot.unsent.drafts;
        match (other, drafts.get_mut(&id)) {
            (Some(other), Some(kept)) => kept.key = other,
            (None, Some(kept)) if is_edited_over => kept.is_beneath = true,
            (None, Some(kept)) => kept.is_left = true,
            _ => {}
        }
    }

    /// The message `sent`, which went out from the composer of `from` with the press `pressed` as `draft` with
    /// `comments`, came back: it is a draft of its own, whole, that waits beside the composer of `to`. Its words begin
    /// with those of `repeats`.
    pub(crate) fn is_a_draft_again(
        &mut self,
        (sent, pressed, from): (&PromptSubmissionSnapshot, Press, &DraftKey),
        (draft, comments, repeats): (Draft, Claim, Vec<Repeated>),
        to: &DraftKey,
    ) -> DraftId {
        let own = repeats.iter().fold(draft.text.as_str(), |rest, before| before.since(rest).unwrap_or(rest));
        let own = Repeated::new(sent.message_id.clone(), own.to_owned());
        let back: Vec<Repeated> = repeats.into_iter().chain([own]).collect();
        // A message does not say who pays. The composer does, unless another model was picked since.
        let model = (sent.model.clone(), &sent.variant);
        let is_its = |pick: &&ModelPick| (Some(pick.model.engine_ref()), &pick.variant) == model;
        let written = Written {
            comments: if comments.is_sure { comments.taken } else { Vec::new() },
            tier: sent.tier,
            pick: self.snapshot.picked_models.get(from).filter(is_its).cloned(),
            back: back.iter().map(PersistedRepeated::from).collect(),
            unclear: self.snapshot.unclear_of(&back),
            before_edit: None,
            draft: Draft {
                made_of: Some(sent.message_id.clone()),
                agent_of: draft.agent.as_ref().map(|_| sent.message_id.clone()),
                named: BTreeMap::new(),
                ..draft
            },
        };
        self.typed.last += 1;
        let (id, after, waits) = (DraftId(self.typed.last), Some(pressed), Some(sent.message_id.clone()));
        let (key, is_left) = (to.clone(), self.closed.contains(&to.window));
        let kept = KeptDraft { revision: 1, key, typed: 0, after, waits, is_left, is_beneath: false, written };
        self.snapshot.unsent.drafts.insert(id, kept);
        id
    }

    /// `texts` were kept by an earlier run: its drafts and its messages are there as they were. No window has one of
    /// those drafts until it shows the chat ([`Self::chat_shown`]), and what becomes of a message
    /// [`crate::outgoing::plan_outgoing_steps`] says. What was typed in this run already is newer, and so is what was
    /// read before: what could not be read then may come at any time.
    pub(crate) fn unsent_read(&mut self, texts: UnsentTexts) {
        self.shown.is_read = true;
        let unproven = texts.unproven_with_words();
        let UnsentTexts {
            pressed,
            drafts,
            writing,
            outgoing,
            mut commands,
            goes_on,
            last,
            models,
            left,
            called,
            stopped,
            ..
        } = texts;
        let was_sent_to: BTreeSet<SessionId> = models.keys().chain(last.keys()).cloned().collect();
        called::go_on_with(called, &mut self.snapshot.unsent.called);
        stopped::go_on_with(stopped, &mut self.snapshot.unsent.stopped);
        for (chat, whose) in texts.summaries {
            let of_chat = self.snapshot.unsent.summaries.entry(chat).or_insert_with(|| whose.clone());
            if *of_chat != whose {
                // Which of them waits there nobody can say.
                *of_chat = Whose::NotKnown;
            }
        }
        let given_back: BTreeSet<_> = self.snapshot.unsent.given_back.keys().cloned().collect();
        self.snapshot.unsent.given_back.extend(texts.given_back);
        self.snapshot.presses_go_on_from(pressed);
        self.snapshot.unsent.goes_on_from(pressed);
        self.snapshot.goes_on.extend(goes_on);
        for (chat, model) in models {
            self.snapshot.last_models.entry(chat).or_insert(model);
        }
        for (chat, press) in last {
            if !press.is_unheard {
                self.was_in_tier_since(&chat, press.pressed);
            }
            self.is_pressed_last(&chat, press);
        }
        let last = drafts.iter().map(|(id, kept)| id.0.max(kept.typed)).max().unwrap_or_default();
        self.typed.go_on_from(last, &mut self.snapshot.unsent);
        self.snapshot.aside.values_mut().for_each(|aside| aside.goes_on_from(last));
        // A window that showed a chat without the draft it has here goes on with that as if it showed it now.
        self.shown.shown.retain(|key| !drafts.values().any(|kept| kept.key.session == key.session));
        let mut numbers: Vec<u64> = writing.iter().filter_map(CommentWriting::of).map(|id| id.0).collect();
        writing.into_iter().for_each(|writing| self.leave_writing(writing));
        // The windows of that run are closed, and none of this one is one of them, nor of another that was read.
        let mut windows: BTreeMap<WindowId, WindowId> = BTreeMap::new();
        let mut closed = |key: &mut DraftKey| {
            let next = WindowId::new(u64::MAX - self.closed.len() as u64);
            key.window = *windows.entry(key.window).or_insert(next);
            self.closed.insert(key.window);
        };
        commands.values_mut().filter_map(|of| of.said.as_mut()).for_each(|said| closed(&mut said.key));
        self.snapshot.commands.extend(commands);
        for (chat, left) in left {
            self.snapshot.engines.left.entry(chat).or_default().goes_on_with(left);
        }
        let (mut unknown, mut refused, mut not_begun) = (Vec::new(), Vec::new(), Vec::new());
        let mut never_began = BTreeSet::new();
        for (id, mut kept) in drafts {
            closed(&mut kept.key);
            if !kept.is_left_without(&given_back) {
                continue;
            }
            kept.is_left |= kept.waits.is_some();
            numbers.extend(kept.written.comments.iter().map(|comment| comment.id.0));
            for sent in &kept.written.unclear {
                let (key, before) = (kept.key.clone(), Unclear::from(sent.clone()));
                match sent.refused {
                    Some(error) => refused.push((key, before, error)),
                    None => unknown.push((key, before)),
                }
            }
            self.snapshot.unsent.drafts.insert(id, kept);
        }
        for (id, persisted) in outgoing {
            if self.snapshot.outgoing.contains_key(&id) || self.snapshot.is_admitted(&id) || given_back.contains(&id) {
                continue;
            }
            let mut rec = persisted.into_record();
            rec.is_of_unread = self.account_seen == AccountSeen::Unread;
            closed(&mut rec.key);
            if !self.snapshot.may_have_gone(&id) && matches!(rec.place, OutgoingPlace::Going { .. }) {
                // Its chat was looked at and it never went out, so no engine is asked for it: what another command left
                // there would pass for its own.
                rec.place = OutgoingPlace::Here { prior_engine: None };
            }
            if rec.key.session.is_none() && rec.wish != OutgoingWish::Drop && !rec.is_in_draft() {
                // No engine said that it has this chat, so no page shows it: until one says what became of the message
                // it is a draft for the next new chat, and the user can send it. One that is there already gave its
                // draft back, which this document has, unless the user took it away since.
                if let OutgoingPlace::Going { engine } | OutgoingPlace::Leaving { engine, .. } = rec.place {
                    (rec.place, rec.wish) =
                        (OutgoingPlace::Unknown { engine, fence: UnknownFence::Untouched }, OutgoingWish::None);
                }
                not_begun.push(id.clone());
            }
            numbers.extend(rec.comments.taken().iter().map(|comment| comment.id.0));
            unknown.extend(rec.unclear.iter().map(|sent| (rec.key.clone(), sent.clone())));
            // No engine has a chat that none was told of.
            let is_told = |chat: &SessionId| rec.place.engine().is_some() || was_sent_to.contains(chat);
            never_began.extend(rec.key.session.clone().filter(|chat| rec.starts_chat && !is_told(chat)));
            match (rec.place, rec.wish) {
                (OutgoingPlace::Here { prior_engine: None }, OutgoingWish::Drop) => {
                    self.snapshot.is_left_in_the_queue(&rec);
                    continue;
                }
                (OutgoingPlace::Unknown { engine, .. }, OutgoingWish::Drop) => {
                    rec.place = OutgoingPlace::Leaving { engine, step: LeavingStep::Withdraw };
                }
                (OutgoingPlace::Unknown { .. }, _) => {
                    rec.is_unclear = true;
                    unknown.push((rec.key.clone(), Unclear::of(rec.to_prepared())));
                }
                _ => {}
            }
            self.snapshot.outgoing.insert(id, rec);
        }
        // Until an engine says whether it has one of these, that is in the list as the user left it, whatever hangs on it.
        for (chat, Unproven { directory, sent }) in unproven {
            let is_listed = self.snapshot.chats.get(&chat).is_some_and(KnownChat::is_listed);
            if !is_listed && !never_began.contains(&chat) {
                self.snapshot.chat_is_to_begin(chat.clone(), directory, sent.as_deref().unwrap_or_default());
                self.unproven.insert(chat);
            }
        }
        self.comments_written = numbers.into_iter().fold(self.comments_written, u64::max);
        unknown.into_iter().for_each(|(key, sent)| self.is_unknown_still(key, sent));
        for (key, sent, error) in refused {
            self.went_out(key, sent, SubmissionState::Rejected { error });
        }
        for id in not_begun {
            if self.snapshot.outgoing[&id].place.is_here() {
                self.finish_outgoing_return_to_draft(&id);
            } else {
                self.comes_back(&id);
            }
        }
        never_began.iter().for_each(|chat| self.is_of_the_next_new_chat(chat));
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// An engine says that it has no chat `session`. When that is one an earlier run gave its name and no engine named
    /// since, it never began, and all there is of it is [in the next new chat](Self::is_of_the_next_new_chat): no list has
    /// it any more. `false` for every other chat, which was there and is gone.
    pub fn chat_never_began(&mut self, session: &SessionId) -> bool {
        let Snapshot { admitted, chats, commands, .. } = &mut self.snapshot;
        let was_listed = chats.get(session).is_some_and(KnownChat::is_listed);
        if !self.unproven.remove(session) || was_listed || admitted.contains_key(session) {
            return false;
        }
        commands.values_mut().filter(|of| &of.chat == session).for_each(|of| of.is_not_found = true);
        self.is_of_the_next_new_chat(session);
        self.never_began.push(session.clone());
        true
    }

    /// No engine has the chat `session`: what was sent and written there is of the next new chat, whole and once, as if the
    /// user had never left that one. What an earlier run sent is in its draft, and is the message it was when it is sent
    /// from there. A window that writes there goes on in its new chat, unless it has something else in that.
    fn is_of_the_next_new_chat(&mut self, session: &SessionId) {
        let is_its = |key: &DraftKey| key.session.as_ref() == Some(session);
        for key in self.composers(is_its) {
            let slot = DraftKey { session: None, ..key.clone() };
            if self.free_composer(&slot).is_some() {
                self.hand_over(&key, &slot);
            }
            self.keep_draft(&key);
            self.empties(&key);
            self.release_attachments(&key);
            if !self.closed.contains(&key.window)
                && let Some(window) = self.a_closed_window()
            {
                // What is no draft of the new chat of its window does not go along with that.
                self.snapshot.unsent.moved(&key, &DraftKey { window, ..key.clone() });
            }
        }
        let Snapshot { outgoing, submissions, latest, writing, commands, unsent, .. } = &mut self.snapshot;
        for kept in unsent.drafts.values_mut().filter(|kept| is_its(&kept.key)) {
            (kept.key.session, kept.is_left) = (None, true);
        }
        let mut sent = Vec::new();
        for (id, rec) in outgoing.iter_mut().filter(|(_, rec)| is_its(&rec.key)) {
            // Whichever of them goes out first begins it.
            (rec.key.session, rec.starts_chat, rec.disk_dirty) = (None, true, true);
            sent.extend(rec.from_restart.then(|| (id.clone(), rec.wish)));
        }
        let said = commands.values_mut().filter_map(|of| of.said.as_mut()).map(|said| &mut said.key);
        let of_it = said.chain(submissions.values_mut().map(|sent| &mut sent.key));
        let of_it = of_it.chain(writing.values_mut().map(|writing| &mut writing.draft));
        of_it.filter(|key| is_its(key)).for_each(|key| key.session = None);
        for (key, id) in std::mem::take(latest) {
            let is_moved = is_its(&key);
            let to = DraftKey { session: key.session.filter(|_| !is_moved), ..key };
            if !is_moved || !latest.contains_key(&to) {
                latest.insert(to, id);
            }
        }
        self.snapshot.chat_unused(session);
        // Every new chat goes on with what is there now as if it was shown for the first time.
        self.shown.shown.retain(|key| key.session.is_some());
        for (id, wish) in sent {
            match wish {
                OutgoingWish::Drop => self.finish_outgoing_drop(&id),
                _ => self.finish_outgoing_return_to_draft(&id),
            }
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// A window that is none, for what waits in no open one.
    pub(crate) fn a_closed_window(&mut self) -> Option<WindowId> {
        let window = (0..=u64::MAX).rev().map(WindowId::new).find(|window| !self.closed.contains(window))?;
        self.closed.insert(window);
        Some(window)
    }

    /// Nobody knew in an earlier run what became of `sent`, which went out from the composer of `key`.
    pub(crate) fn is_unknown_still(&mut self, key: DraftKey, sent: Unclear) {
        let (cause, id) = (AmbiguousSendCause::DurabilityUnconfirmed, sent.submission.message_id.clone());
        if self.went_out(key.clone(), sent, SubmissionState::Unconfirmed { cause }) {
            self.snapshot.latest.insert(key, id);
        }
    }

    /// `sent` went out from the composer of `key` in an earlier run and ended as `state` says. Whether that is new.
    fn went_out(&mut self, key: DraftKey, sent: Unclear, state: SubmissionState) -> bool {
        let id = sent.submission.message_id.clone();
        if self.snapshot.submissions.contains_key(&id) || self.snapshot.is_admitted(&id) {
            return false;
        }
        let rec = self.snapshot.outgoing.get(&id);
        // The words of those it repeats are in the draft it is in.
        let repeated = |message: &MessageId| Repeated::new(message.clone(), String::new());
        let (repeats, unclear) = rec.map_or_else(
            || (sent.repeats.iter().map(repeated).collect(), Vec::new()),
            |rec| (rec.repeats.clone(), rec.unclear.clone()),
        );
        let ends_edit = rec.is_some_and(|rec| rec.ends_edit);
        let record = SubmissionRecord {
            key,
            seq: self.handed_over_at(&id, sent.pressed),
            pressed: sent.pressed,
            whose: sent.whose,
            submission: sent.submission,
            confirmed: sent.draft,
            state,
            unconfirmed: match state {
                SubmissionState::Unconfirmed { cause } => Some(cause),
                _ => None,
            },
            sent_before: None,
            sent_before_seq: None,
            comments: sent.comments,
            repeats,
            unclear,
            ends_edit,
            is_stopped: false,
        };
        self.snapshot.submissions.insert(id, record).is_none()
    }

    /// Every draft of a new chat of `before` goes on here by its identity: in its composer, or for the next new chat once
    /// its window is closed. What nobody knew of the messages in one is of an engine whose chats are gone.
    pub(crate) fn takes_over_new_chats(&mut self, before: &SessionService) {
        fn of_new<V: Clone>(all: &BTreeMap<DraftKey, V>) -> BTreeMap<DraftKey, V> {
            all.iter().filter(|(key, _)| key.session.is_none()).map(|(key, of)| (key.clone(), of.clone())).collect()
        }
        let had = &before.snapshot;
        self.snapshot.unsent.goes_on_from(had.unsent.pressed);
        (self.snapshot.drafts, self.snapshot.comments) = (of_new(&had.drafts), of_new(&had.comments));
        self.snapshot.chosen_tiers = of_new(&had.chosen_tiers);
        self.snapshot.picked_models = of_new(&had.picked_models);
        self.snapshot.goes_on = had.goes_on.clone();
        self.back = of_new(&before.back);
        self.typed = TypedTexts { last: before.typed.last, composers: of_new(&before.typed.composers) };
        self.typed.composers.values_mut().for_each(|composer| composer.was.unclear.clear());
        let drafts = had.unsent.drafts.iter().filter(|(_, kept)| kept.key.session.is_none());
        self.snapshot.unsent.drafts = drafts.map(|(id, kept)| (*id, kept.clone())).collect();
        self.snapshot.unsent.drafts.values_mut().for_each(|kept| kept.written.unclear.clear());
        self.shown.shown = before.shown.shown.iter().filter(|key| key.session.is_none()).cloned().collect();
        (self.closed, self.composing) = (before.closed.clone(), before.composing.clone());
        self.composing.retain(|key| key.session.is_none());
    }

    /// Goes on with the drafts of `since` that none of its composers has, which `typed` are, and with its edits `aside`.
    pub(crate) fn drafts_join(
        &mut self,
        since: &UnsentTexts,
        typed: &TypedTexts,
        aside: impl IntoIterator<Item = (DraftKey, Aside)>,
    ) {
        let is_shown = |id: DraftId| typed.composers.values().any(|composer| since.shown_in(composer) == Some(id));
        let joins = |id: &DraftId| !is_shown(*id) || since.edited_over(*id).is_some();
        let joined: Vec<_> = since.drafts.iter().filter(|(id, _)| joins(id)).collect();
        let first = self.typed.last + 1;
        self.typed.last += joined.len() as u64;
        let now = |id: DraftId| (first..).zip(&joined).find(|(_, (was, _))| **was == id).map(|(now, _)| DraftId(now));
        let goes_on = |aside: Aside| Aside { before: aside.before.and_then(now), ..aside };
        for (id, kept) in &joined {
            let mut kept = (*kept).clone();
            kept.written.before_edit = kept.written.before_edit.map(goes_on);
            self.snapshot.unsent.drafts.extend(now(**id).map(|id| (id, kept)));
        }
        self.snapshot.aside.extend(aside.into_iter().map(|(key, aside)| (key, goes_on(aside))));
    }
}
