//! The texts and outgoing submissions kept across runs (v3, I-41, T15).
//!
//! One document on disk (`UnsentTextsFileStore`, single writer on the host lane) holds:
//! 1. Unsent drafts per chat (`None` = the new chat), including text, mentions, attachments with their
//!    revisions, review comments, agent, model, variant, tier, and any returned message metadata; and
//! 2. Every [`OutgoingRecord`] from press until the message has ended (seen as a user message of the chat,
//!    wholly back in a draft on disk, or dropped by the user with no engine holding it).

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{MessageId, SessionId};
use codepuppy_contracts::models::{EngineModelRef, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{
    AmbiguousSendCause, ChangeSide, CommentId, CommentedLine, PromptSubmissionSnapshot,
};
use serde::{Deserialize, Serialize};

use crate::comments::{Claim, ReviewComment};
use crate::composer::{Mention, SentCommand, mentioned_in};
use crate::on_its_way::{ClosedChatDraft, Repeated, Unclear, since};
use crate::outgoing::{OutgoingPlace, OutgoingRecord, OutgoingWish};
use crate::{Draft, DraftKey, SessionService, Snapshot, SubmissionRecord, SubmissionState};

/// `v` of the document this build reads and writes (bumped 2 -> 3 for `OutgoingRecord`; old versions are not read).
const VERSION: u32 = 3;

/// What was in the composer as the user began to edit a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Aside {
    pub(crate) draft: Draft,
    /// Review comments that were over the composer before the edit began.
    pub(crate) comments: Vec<ReviewComment>,
    /// What the message said and took along, as it came there.
    pub(crate) edited: Draft,
    /// Review comments restored from the edited message onto the composer.
    pub(crate) edited_comments: Vec<ReviewComment>,
    /// The user takes the edit back, or it is one of an earlier run: whether it is over the chat says.
    pub(crate) is_undone: bool,
}

impl Aside {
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
pub(crate) struct PersistedComment {
    id: u64,
    revision: u32,
    path: String,
    side: PersistedSide,
    line: u32,
    is_changed: bool,
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    excerpt: Option<String>,
    turn: MessageId,
    patch: Sha256Digest,
    note: String,
}

impl From<&ReviewComment> for PersistedComment {
    fn from(c: &ReviewComment) -> Self {
        Self {
            id: c.id.0,
            revision: c.revision,
            path: c.line.path.clone(),
            side: c.line.side.into(),
            line: c.line.line,
            is_changed: c.line.is_changed,
            text: c.line.text.clone(),
            excerpt: c.line.excerpt.clone(),
            turn: c.line.turn.clone(),
            patch: c.line.patch,
            note: c.note.clone(),
        }
    }
}

impl From<PersistedComment> for ReviewComment {
    fn from(c: PersistedComment) -> Self {
        Self {
            id: CommentId(c.id),
            revision: c.revision,
            line: CommentedLine {
                path: c.path,
                side: c.side.into(),
                line: c.line,
                is_changed: c.is_changed,
                text: c.text,
                excerpt: c.excerpt,
                turn: c.turn,
                patch: c.patch,
            },
            note: c.note,
        }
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
}

impl From<&Repeated> for PersistedRepeated {
    fn from(r: &Repeated) -> Self {
        Self { message: r.message.clone(), text: r.text.clone() }
    }
}

impl From<PersistedRepeated> for Repeated {
    fn from(r: PersistedRepeated) -> Self {
        Self { message: r.message, text: r.text }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PersistedUnclear {
    submission: PromptSubmissionSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<SentCommand>,
    draft: Draft,
    comments: PersistedClaim,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    repeats: Vec<MessageId>,
}

impl From<&Unclear> for PersistedUnclear {
    fn from(u: &Unclear) -> Self {
        Self {
            submission: u.submission.clone(),
            command: u.command.clone(),
            draft: u.draft.clone(),
            comments: PersistedClaim::from(&u.comments),
            repeats: u.repeats.clone(),
        }
    }
}

impl From<PersistedUnclear> for Unclear {
    fn from(u: PersistedUnclear) -> Self {
        Self {
            submission: u.submission,
            command: u.command,
            draft: u.draft,
            comments: Claim::from(u.comments),
            repeats: u.repeats,
        }
    }
}

/// Persisted form of [`OutgoingRecord`] stored in [`UnsentTexts`] on disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PersistedOutgoing {
    pub(crate) key: DraftKey,
    pub(crate) submission: PromptSubmissionSnapshot,
    pub(crate) confirmed: Draft,
    #[serde(default)]
    pub(crate) comments: PersistedClaim,
    pub(crate) place: OutgoingPlace,
    #[serde(default)]
    pub(crate) wish: OutgoingWish,
    #[serde(default)]
    pub(crate) starts_chat: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) command: Option<SentCommand>,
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
}

impl PersistedOutgoing {
    pub(crate) fn from_record(rec: &OutgoingRecord) -> Self {
        Self {
            key: rec.key.clone(),
            submission: rec.submission.clone(),
            confirmed: rec.confirmed.clone(),
            comments: PersistedClaim::from(&rec.comments),
            place: rec.persisted_place(),
            wish: rec.wish,
            starts_chat: rec.starts_chat,
            command: rec.command.clone(),
            ends_edit: rec.ends_edit,
            repeats: rec.repeats.iter().map(PersistedRepeated::from).collect(),
            unclear: rec.unclear.iter().map(PersistedUnclear::from).collect(),
            is_unclear: rec.is_unclear,
            model_decided: rec.model_decided,
        }
    }

    pub(crate) fn into_record(self) -> OutgoingRecord {
        OutgoingRecord {
            key: self.key,
            submission: self.submission,
            confirmed: self.confirmed,
            comments: Claim::from(self.comments),
            place: self.place,
            wish: self.wish,
            starts_chat: self.starts_chat,
            command: self.command,
            ends_edit: self.ends_edit,
            repeats: self.repeats.into_iter().map(Repeated::from).collect(),
            unclear: self.unclear.into_iter().map(Unclear::from).collect(),
            is_unclear: self.is_unclear,
            model_decided: self.model_decided,
            from_restart: true,
            saved_for: None,
            disk_dirty: false,
            active_step: None,
            failures: 0,
            retry_at_ms: None,
        }
    }
}

/// Persisted draft content of a chat (text, mentions, attachments + revisions, comments, model, tier).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UnsentText {
    pub(crate) text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) mentions: Vec<Mention>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) attachments: Vec<crate::AttachmentRef>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) revisions: BTreeMap<String, Sha256Digest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) comments: Vec<PersistedComment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<EngineModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) variant: Option<ReasoningVariantId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tier: Option<PermissionTier>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) back: Vec<PersistedRepeated>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) returned_submission: Option<PromptSubmissionSnapshot>,
}

impl UnsentText {
    fn of(draft: &Draft) -> Self {
        let mentions = mentioned_in(&draft.text, &draft.mentions).into_iter().map(|(_, mention)| mention.clone());
        Self { text: draft.text.clone(), mentions: mentions.collect(), ..Self::default() }
    }

    fn of_full(
        draft: &Draft,
        comments: &[ReviewComment],
        tier: Option<PermissionTier>,
        back: &[Repeated],
        returned_submission: Option<PromptSubmissionSnapshot>,
    ) -> Self {
        let mentions: Vec<Mention> =
            mentioned_in(&draft.text, &draft.mentions).into_iter().map(|(_, mention)| mention.clone()).collect();
        let has_content = !draft.text.is_empty() || !draft.attachments.is_empty() || !comments.is_empty();
        if !has_content {
            return Self::default();
        }
        Self {
            text: draft.text.clone(),
            mentions,
            attachments: draft.attachments.clone(),
            revisions: draft.revisions.clone(),
            comments: comments.iter().map(PersistedComment::from).collect(),
            agent: draft.agent.clone(),
            model: draft.model.clone(),
            variant: draft.variant.clone(),
            tier,
            back: back.iter().map(PersistedRepeated::from).collect(),
            returned_submission,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty() && self.attachments.is_empty() && self.comments.is_empty()
    }
}

/// The unsent text a chat had as one of its messages took the place of it to be edited, and what that said.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct BeforeEdit {
    #[serde(flatten)]
    unsent: UnsentText,
    edited: String,
}

/// What is kept of a chat.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptChat {
    #[serde(flatten)]
    unsent: UnsentText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before_edit: Option<BeforeEdit>,
}

impl KeptChat {
    fn is_empty(&self) -> bool {
        self.unsent.is_empty() && self.before_edit.is_none()
    }
}

/// The unsent texts and active outgoing submissions persisted across runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnsentTexts {
    chats: BTreeMap<Option<SessionId>, KeptChat>,
    pub(crate) outgoing: BTreeMap<MessageId, PersistedOutgoing>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    new_chat: Option<KeptChat>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    chats: BTreeMap<SessionId, KeptChat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    outgoing: Vec<PersistedOutgoing>,
}

impl UnsentText {
    pub(crate) fn strip_non_text_of(&mut self, rec: &OutgoingRecord, is_gone: impl Fn(&MessageId) -> bool) {
        self.back.retain(|r| !is_gone(&r.message));
        self.mentions = mentioned_in(&self.text, &self.mentions).into_iter().map(|(_, m)| m.clone()).collect();
        self.attachments.retain(|file| {
            !rec.confirmed.attachments.contains(file)
                || !crate::prompt::same_revision(rec.confirmed.revisions.get(&file.url), self.revisions.get(&file.url))
        });
        self.revisions.retain(|url, _| self.attachments.iter().any(|f| &f.url == url));
        if self.text.is_empty() && self.attachments.is_empty() {
            if (&self.model, &self.variant) == (&rec.confirmed.model, &rec.confirmed.variant) {
                (self.model, self.variant) = (None, None);
            }
            if self.agent == rec.confirmed.agent {
                self.agent = None;
            }
        }
        if rec.comments.is_sure {
            self.comments.retain(|c| {
                let rev = ReviewComment::from(c.clone());
                !rec.comments.taken().iter().any(|taken| taken.is_same_revision(&rev))
            });
        }
        if self.is_empty() && self.tier == rec.submission.tier {
            self.tier = None;
        }
        if self.returned_submission.as_ref().is_some_and(|s| is_gone(&s.message_id)) {
            self.returned_submission = None;
        }
    }
}

impl UnsentTexts {
    /// What the document `bytes` keeps (strictly version `3`; older or unreadable documents keep nothing).
    pub fn decode(bytes: &[u8]) -> Self {
        let read = serde_json::from_slice(bytes).ok().filter(|document: &Document| document.v == VERSION);
        let Document { new_chat, chats, outgoing, .. } = read.unwrap_or_default();
        let texts = chats.into_iter().map(|(session, text)| (Some(session), text));
        let chats = texts.chain(new_chat.map(|text| (None, text))).filter(|(_, kept)| !kept.is_empty()).collect();
        let outgoing = outgoing.into_iter().map(|rec| (rec.submission.message_id.clone(), rec)).collect();
        Self { chats, outgoing }
    }

    pub fn encode(&self) -> Vec<u8> {
        let (new_chat, chats): (Vec<_>, Vec<_>) = self.chats.iter().partition(|(chat, _)| chat.is_none());
        let document = Document {
            v: VERSION,
            new_chat: new_chat.first().map(|(_, text)| (*text).clone()),
            chats: chats.into_iter().filter_map(|(chat, text)| Some((chat.clone()?, text.clone()))).collect(),
            outgoing: self.outgoing.values().cloned().collect(),
        };
        serde_json::to_vec(&document).unwrap_or_default()
    }

    pub fn of(&self, chat: Option<&SessionId>) -> Option<&str> {
        self.chats.get(&chat.cloned()).map(|kept| kept.unsent.text.as_str()).filter(|text| !text.is_empty())
    }

    /// Whether an outgoing record with `id` is currently persisted in this snapshot.
    pub fn has_outgoing(&self, id: &MessageId) -> bool {
        self.outgoing.contains_key(id)
    }

    pub(crate) fn forget(&mut self, chat: SessionId) {
        self.chats.remove(&Some(chat.clone()));
        self.outgoing.retain(|_, rec| {
            rec.key.session.as_ref() != Some(&chat) && rec.submission.session_id.as_ref() != Some(&chat)
        });
    }

    pub(crate) fn remove_chat(&mut self, chat: &Option<SessionId>) {
        self.chats.remove(chat);
    }

    pub(crate) fn keep_parked(&mut self, chat: Option<SessionId>, parked: &ClosedChatDraft) {
        let unsent = UnsentText::of_full(
            &parked.draft,
            &parked.comments,
            parked.tier,
            &parked.back,
            parked.returned_submission.clone(),
        );
        let before_edit = self.chats.get(&chat).and_then(|k| k.before_edit.clone());
        let kept = KeptChat { unsent, before_edit };
        if kept.is_empty() {
            self.chats.remove(&chat);
        } else {
            self.chats.insert(chat, kept);
        }
    }

    /// Strips a `Here` or arrived [`OutgoingRecord`]'s text, attachments, revisions, comments, model, and tier
    /// from `self.chats[chat]`, removing the entry when nothing unsent remains.
    pub(crate) fn strip_record(
        &mut self,
        chat: Option<&SessionId>,
        rec: &OutgoingRecord,
        is_gone: impl Fn(&MessageId) -> bool,
    ) {
        let key = chat.cloned();
        let mut remove = false;
        if let Some(kept) = self.chats.get_mut(&key) {
            let u = &mut kept.unsent;
            if u.back.iter().any(|r| is_gone(&r.message)) {
                let back_vec: Vec<Repeated> = u.back.iter().cloned().map(Repeated::from).collect();
                u.text = crate::on_its_way::without(&u.text, &back_vec, &is_gone);
            } else if !rec.confirmed.text.is_empty()
                && let Some(rest) = since(&u.text, &rec.confirmed.text)
            {
                u.text = rest.to_owned();
            }
            u.strip_non_text_of(rec, is_gone);
            remove = kept.is_empty();
        }
        if remove {
            self.chats.remove(&key);
        }
    }

    /// Removes any trace of a message matching `is_gone` from `self.chats` when no `OutgoingRecord` remains.
    pub(crate) fn strip_by_id(&mut self, is_gone: impl Fn(&MessageId) -> bool) {
        self.chats.retain(|_, kept| {
            let u = &mut kept.unsent;
            let matched_back = u.back.iter().any(|r| is_gone(&r.message));
            let matched_sub = u.returned_submission.as_ref().is_some_and(|s| is_gone(&s.message_id));
            if matched_back || matched_sub {
                if matched_back {
                    let back_vec: Vec<Repeated> = u.back.iter().cloned().map(Repeated::from).collect();
                    u.text = crate::on_its_way::without(&u.text, &back_vec, &is_gone);
                    u.back.retain(|r| !is_gone(&r.message));
                }
                u.mentions = mentioned_in(&u.text, &u.mentions).into_iter().map(|(_, m)| m.clone()).collect();
                if matched_sub {
                    u.returned_submission = None;
                }
                if u.text.is_empty() && u.back.is_empty() {
                    u.attachments.clear();
                    u.revisions.clear();
                    u.comments.clear();
                    (u.model, u.variant, u.agent, u.tier) = (None, None, None, None);
                }
            }
            !kept.is_empty()
        });
    }

    fn keep(&mut self, chat: Option<SessionId>, entry: KeptDraft<'_>) {
        let before_edit = entry
            .aside
            .filter(|aside| !aside.draft.text.is_empty())
            .map(|aside| BeforeEdit { unsent: UnsentText::of(&aside.draft), edited: aside.edited.text.clone() });
        let kept = KeptChat {
            unsent: UnsentText::of_full(entry.draft, entry.comments, entry.tier, entry.back, entry.returned_submission),
            before_edit,
        };
        if kept.is_empty() {
            self.chats.remove(&chat);
        } else {
            self.chats.insert(chat, kept);
        }
    }
}

struct KeptDraft<'a> {
    draft: &'a Draft,
    comments: &'a [ReviewComment],
    tier: Option<PermissionTier>,
    back: &'a [Repeated],
    returned_submission: Option<PromptSubmissionSnapshot>,
    aside: Option<&'a Aside>,
}

/// Which chats a window showed since the kept texts are known.
#[derive(Clone, Debug, Default)]
pub(crate) struct ShownChats {
    /// The texts of earlier runs were read.
    is_read: bool,
    shown: BTreeSet<DraftKey>,
}

/// Which text of a chat is the newest. Every text that is typed gets a number; the draft it is in, the message
/// sent from it and what is kept of its chat go by that.
#[derive(Clone, Debug, Default)]
pub(crate) struct TypedTexts {
    last: u64,
    /// The text in each draft.
    drafts: BTreeMap<DraftKey, u64>,
    /// The text each chat was left with, also when there is nothing of it any more. One of an earlier run has no
    /// number yet and is older than all.
    chats: BTreeMap<Option<SessionId>, u64>,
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

impl TypedTexts {
    /// The user typed what is in the draft of `key`.
    pub(crate) fn typed(&mut self, key: &DraftKey) {
        self.last += 1;
        self.drafts.insert(key.clone(), self.last);
    }

    /// The draft of `key` was given what is kept of its chat.
    pub(crate) fn given(&mut self, key: DraftKey) {
        let kept = self.chats.get(&key.session).copied().unwrap_or_default();
        self.drafts.insert(key, kept);
    }

    /// The draft of `from` is that of `to` now.
    pub(crate) fn moved(&mut self, from: &DraftKey, to: &DraftKey) {
        if let Some(text) = self.of(from) {
            self.drafts.insert(to.clone(), text);
        }
    }

    pub(crate) fn discarded(&mut self, key: &DraftKey) {
        self.drafts.remove(key);
    }

    /// The draft among those `of` names that was typed in last.
    pub(crate) fn last_typed(&self, of: impl Fn(&DraftKey) -> bool) -> Option<&DraftKey> {
        let typed = self.drafts.iter().filter(|(key, _)| of(key));
        typed.max_by_key(|(_, number)| **number).map(|(key, _)| key)
    }

    /// The number of the text in the draft of `key`, if one was ever typed there.
    pub(crate) fn of(&self, key: &DraftKey) -> Option<u64> {
        self.drafts.get(key).copied()
    }

    /// Whether `key`'s typed text is at least as new as what is kept for its chat.
    pub(crate) fn is_current(&self, key: &DraftKey) -> bool {
        self.of(key).is_some_and(|number| self.chats.get(&key.session).is_none_or(|kept| *kept <= number))
    }
}

impl Snapshot {
    /// Synchronizes `self.unsent.outgoing` with `self.outgoing`.
    pub(crate) fn sync_outgoing_to_unsent(&mut self) {
        self.unsent.outgoing = self
            .outgoing
            .iter()
            .filter(|(_, rec)| {
                let is_gone = rec
                    .submission
                    .session_id
                    .as_ref()
                    .or(rec.key.session.as_ref())
                    .is_some_and(|ses| self.is_gone(ses));
                !is_gone
            })
            .map(|(id, rec)| (id.clone(), PersistedOutgoing::from_record(rec)))
            .collect();
    }

    /// Keeps what is typed in the draft of `key` as the unsent text of its chat, behind any `Here` outgoing
    /// messages waiting to leave for an engine, and what an old message that is edited took the place of.
    pub(crate) fn keep_unsent(&mut self, key: &DraftKey, typed: &mut TypedTexts) {
        self.keep_unsent_with_back(key, &[], typed);
    }

    pub(crate) fn keep_unsent_with_back(&mut self, key: &DraftKey, back: &[Repeated], typed: &mut TypedTexts) {
        let mut draft = self.drafts.get(key).cloned().unwrap_or_default();
        let is_same_here = |rec: &&OutgoingRecord| {
            rec.wish != OutgoingWish::Drop
                && rec.persisted_place().is_here()
                && !rec.is_in_draft()
                && (&rec.key == key || key.session.is_some() && rec.submission.session_id == key.session)
        };
        for sent in self.outgoing.values().rev().filter(is_same_here) {
            draft.put_before(
                &sent.confirmed.text,
                sent.confirmed.attachments.clone(),
                sent.confirmed.mentions.clone(),
                sent.confirmed.revisions.clone(),
            );
        }
        // Unless a newer one is kept there.
        let (chat, number) = (&key.session, typed.of(key));
        let Some(number) = number.filter(|number| typed.chats.get(chat).is_none_or(|kept| kept <= number)) else {
            return;
        };
        typed.chats.insert(chat.clone(), number);
        let comments = self.comments_of(key).to_vec();
        let is_empty = draft.text.is_empty() && draft.attachments.is_empty() && comments.is_empty();
        let tier = (!is_empty || !back.is_empty()).then(|| self.chosen_tiers.get(key).copied()).flatten();
        let returned_submission =
            back.last().and_then(|r| self.submissions.get(&r.message)).map(|s| s.submission.clone());
        let aside = self.aside.get(key).cloned();
        // A chat that is gone gets none.
        if is_empty || !chat.as_ref().is_some_and(|session| self.is_gone(session)) {
            let entry = KeptDraft {
                draft: &draft,
                comments: &comments,
                tier,
                back,
                returned_submission,
                aside: aside.as_ref(),
            };
            self.unsent.keep(chat.clone(), entry);
        }
    }

    /// The unsent text for the draft of `key`, whose window shows its chat now: only the first time, and
    /// only while nothing is typed there. The one of the new chat goes to one new chat at a time, and what waits in
    /// another window to be handed to the engine stays there. With it comes what an old message that is edited took
    /// the place of.
    pub(crate) fn unsent_for(&self, key: &DraftKey, shown: &mut ShownChats) -> Option<(UnsentText, Option<Aside>)> {
        if !shown.is_read || !shown.shown.insert(key.clone()) {
            return None;
        }
        let is_typed = |of: &DraftKey| {
            self.drafts.get(of).is_some_and(|draft| !draft.text.is_empty() || !draft.attachments.is_empty())
                || !self.comments_of(of).is_empty()
        };
        let is_elsewhere = key.session.is_none() && self.drafts.keys().any(|of| of.session.is_none() && is_typed(of));
        if is_typed(key) || is_elsewhere {
            return None;
        }
        let KeptChat { mut unsent, before_edit } = self.unsent.chats.get(&key.session).cloned()?;
        for (id, sent) in self.outgoing.iter().filter(|(_, rec)| {
            rec.wish != OutgoingWish::Drop
                && rec.persisted_place().is_here()
                && !rec.is_in_draft()
                && rec.key.session == key.session
        }) {
            unsent.text = since(&unsent.text, &sent.confirmed.text)?.to_owned();
            unsent.strip_non_text_of(sent, |m| m == id);
        }
        if let Some(parked) = self.closed_chat_drafts.get(&key.session) {
            if let Some(rest) = since(&unsent.text, &parked.draft.text) {
                unsent.text = rest.to_owned();
            }
            if parked.draft.attachments == unsent.attachments {
                unsent.attachments.clear();
                unsent.revisions.clear();
            }
            if parked.comments.len() == unsent.comments.len() {
                unsent.comments.clear();
            }
        }
        let aside = before_edit.map(|BeforeEdit { unsent: UnsentText { text, mentions, .. }, edited }| Aside {
            draft: Draft { text, mentions, ..Draft::default() },
            comments: Vec::new(),
            edited: Draft { text: edited, ..Draft::default() },
            edited_comments: Vec::new(),
            is_undone: true,
        });
        (!unsent.is_empty() || aside.is_some()).then_some((unsent, aside))
    }
}

impl SessionService {
    /// `texts` were kept by an earlier run. What was typed in a chat since goes first.
    /// Rule 2: `Here` records are in their draft again with everything they had; every other place is placed
    /// in `Snapshot::outgoing` (`from_restart = true`) to probe the engine read-only by id first (never sent
    /// automatically).
    pub(crate) fn unsent_read(&mut self, texts: UnsentTexts) {
        self.shown.is_read = true;
        let UnsentTexts { chats, outgoing } = texts;
        for (chat, kept) in chats {
            self.snapshot.unsent.chats.entry(chat).or_insert(kept);
        }
        const RESTART_WINDOW: codepuppy_contracts::entities::WindowId =
            codepuppy_contracts::entities::WindowId::new(u64::MAX);
        self.closed.insert(RESTART_WINDOW);
        for (id, persisted) in outgoing {
            if self.snapshot.outgoing.contains_key(&id) || self.snapshot.is_admitted(&id) {
                continue;
            }
            let mut rec = persisted.into_record();
            rec.key.window = RESTART_WINDOW;
            match rec.place {
                OutgoingPlace::Here { prior_engine: None } => {
                    // Strip the prepended `Here` copy from `unsent.chats` before `put_back` (or dropping if `Drop`).
                    self.snapshot.unsent.strip_record(rec.key.session.as_ref(), &rec, |m| m == &id);
                    if rec.wish == OutgoingWish::Drop {
                        continue;
                    }
                    if let Some(target) = self.first_open_draft_for(&rec.key) {
                        rec.key = target;
                    }
                    self.put_back(rec.to_prepared());
                }
                OutgoingPlace::Unknown { engine, fence } => {
                    self.snapshot.unsent.remove_chat(&rec.key.session);
                    if rec.wish == OutgoingWish::Drop {
                        rec.place = OutgoingPlace::Leaving { engine, step: crate::outgoing::LeavingStep::Withdraw };
                        self.snapshot.outgoing.insert(id, rec);
                        continue;
                    }
                    let _ = fence;
                    if let Some(target) = self.first_open_draft_for(&rec.key) {
                        rec.key = target;
                    }
                    let landed = self.put_back(rec.to_prepared());
                    rec.key = landed.clone();
                    rec.is_unclear = true;
                    let sub = SubmissionRecord {
                        key: landed.clone(),
                        submission: rec.submission.clone(),
                        confirmed: rec.confirmed.clone(),
                        state: SubmissionState::Unconfirmed { cause: AmbiguousSendCause::DurabilityUnconfirmed },
                        unconfirmed: Some(AmbiguousSendCause::DurabilityUnconfirmed),
                        seq: self.next_tier_seq(),
                        sent_before: None,
                        sent_before_seq: None,
                        prior_unconfirmed_tier: None,
                        command: rec.command.clone(),
                        repeats: rec.repeats.clone(),
                        unclear: rec.unclear.clone(),
                        ends_edit: rec.ends_edit,
                        is_stopped: false,
                        comments: rec.comments.clone(),
                    };
                    self.snapshot.latest.insert(landed, id.clone());
                    self.snapshot.submissions.insert(id.clone(), sub);
                    self.snapshot.outgoing.insert(id, rec);
                }
                OutgoingPlace::Here { prior_engine: Some(_) }
                | OutgoingPlace::Going { .. }
                | OutgoingPlace::There { .. }
                | OutgoingPlace::Leaving { .. } => {
                    self.snapshot.unsent.strip_record(rec.key.session.as_ref(), &rec, |m| m == &id);
                    self.snapshot.outgoing.insert(id, rec);
                }
            }
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// Applies an [`UnsentText`] loaded on first `ChatShown` into `key`'s composer draft, comments, tier, and
    /// returned message identity.
    pub(crate) fn apply_restored_unsent(&mut self, key: &DraftKey, text: UnsentText) {
        let has_draft_fields = !text.text.is_empty()
            || !text.attachments.is_empty()
            || text.agent.is_some()
            || text.model.is_some()
            || text.variant.is_some();
        if has_draft_fields {
            let draft = self.snapshot.drafts.entry(key.clone()).or_default();
            draft.text = text.text;
            text.mentions.into_iter().for_each(|mention| draft.mention(mention));
            draft.attachments = text.attachments;
            draft.revisions = text.revisions;
            draft.prune_revisions();
            if draft.agent.is_none() {
                draft.agent = text.agent;
            }
            if draft.model.is_none() {
                (draft.model, draft.variant) = (text.model, text.variant);
            }
        }
        if !text.comments.is_empty() {
            let restored: Vec<ReviewComment> = text.comments.into_iter().map(ReviewComment::from).collect();
            for c in &restored {
                self.comments_written = self.comments_written.max(c.id.0);
            }
            self.snapshot.change_comments(key, |now| {
                for comment in restored {
                    if !now.iter().any(|existing| existing.id == comment.id) {
                        now.push(comment);
                    }
                }
            });
        }
        if let Some(tier) = text.tier
            && !self.snapshot.chosen_tiers.contains_key(key)
        {
            self.snapshot.chosen_tiers.insert(key.clone(), tier);
        }
        if !text.back.is_empty() {
            let restored_back: Vec<Repeated> = text.back.into_iter().map(Repeated::from).collect();
            self.back.entry(key.clone()).or_default().extend(restored_back);
        }
        if let Some(submission) = text.returned_submission
            && !self.snapshot.submissions.contains_key(&submission.message_id)
        {
            let id = submission.message_id.clone();
            let confirmed = self.snapshot.drafts.get(key).cloned().unwrap_or_default();
            let sub = SubmissionRecord {
                key: key.clone(),
                submission,
                confirmed,
                state: SubmissionState::Unconfirmed { cause: AmbiguousSendCause::DurabilityUnconfirmed },
                unconfirmed: Some(AmbiguousSendCause::DurabilityUnconfirmed),
                seq: self.next_tier_seq(),
                sent_before: None,
                sent_before_seq: None,
                prior_unconfirmed_tier: None,
                command: None,
                repeats: Vec::new(),
                unclear: Vec::new(),
                ends_edit: false,
                is_stopped: false,
                comments: Claim {
                    taken: self.snapshot.comments_of(key).to_vec(),
                    is_sure: true,
                    outdated: BTreeSet::new(),
                },
            };
            self.snapshot.latest.insert(key.clone(), id.clone());
            self.snapshot.submissions.insert(id, sub);
        }
    }

    fn first_open_draft_for(&self, key: &DraftKey) -> Option<DraftKey> {
        if !self.closed.contains(&key.window) && self.shown.shown.contains(key) {
            return Some(key.clone());
        }
        let is_open = |of: &DraftKey| of.session == key.session && !self.closed.contains(&of.window);
        self.typed.last_typed(is_open).or_else(|| self.shown.find(is_open)).cloned()
    }
}
