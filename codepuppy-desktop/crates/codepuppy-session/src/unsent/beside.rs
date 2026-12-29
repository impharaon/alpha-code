//! A message that came back while something newer was written is set aside: it is seen beside the composer and stays
//! there until the user sends it, as it was sent the first time, or takes it away. What is in the composer meanwhile is
//! the user's, and neither of the two touches it.

use codepuppy_contracts::entities::{InboxItemId, MessageId, SessionId};
use codepuppy_contracts::permissions::PermissionTier;

use super::{Composer, DraftId, KeptDraft, set};
use crate::composer::{ENGINE_AGENT, Mention, Mentioned};
use crate::on_its_way::Repeated;
use crate::{
    Draft, DraftKey, GoesOn, ModelPick, Question, ReviewComment, SessionService, Snapshot, SubmissionRecord, unsent,
};

/// A message that is set aside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetAside<'a> {
    pub message: &'a MessageId,
    /// The draft as it was sent.
    pub said: &'a Draft,
    /// The tier it was sent in, if known.
    pub tier: Option<PermissionTier>,
    /// How many comments go along with it.
    pub comments: usize,
}

/// What the user has in the composer, out of the way while a message that was set aside goes out through it.
#[derive(Clone, Debug)]
pub(crate) struct Lifted {
    pub(crate) key: DraftKey,
    /// What the chat goes on with, whatever the message goes out with.
    pub(crate) goes_on: GoesOn,
    /// The chat that what goes out begins, which is not the one of this composer.
    pub(crate) begins: Option<SessionId>,
    /// What that asks.
    pub(crate) asks: Option<Question>,
    /// The message made of it, where that is to come back.
    pub(crate) comes_back: Option<MessageId>,
    /// The message, which is as it was if it does not go out after all. `None` for one nobody wrote.
    message: Option<(DraftId, KeptDraft)>,
    draft: Option<Draft>,
    comments: Option<Vec<ReviewComment>>,
    tier: Option<PermissionTier>,
    pick: Option<ModelPick>,
    before_edit: Option<unsent::Aside>,
    back: Option<Vec<Repeated>>,
    composer: Option<Composer>,
    is_composing: bool,
    latest: Option<MessageId>,
}

impl Lifted {
    /// What the user has in the composer, and the edit there.
    pub(crate) const fn holds(&self) -> (Option<&Draft>, Option<&unsent::Aside>) {
        (self.draft.as_ref(), self.before_edit.as_ref())
    }
}

impl KeptDraft {
    /// Whether it is set aside in the chat of `key`: every window on a chat shows it, and a new chat those of the new
    /// ones whose window was closed as well.
    fn is_beside(&self, key: &DraftKey) -> bool {
        let is_here = match &key.session {
            Some(session) => self.key.session.as_ref() == Some(session),
            None => self.key == *key || self.key.session.is_none() && self.is_left,
        };
        self.waits.is_some() && is_here
    }
}

impl Snapshot {
    /// Those that are set aside in the chat of `key`, the one sent first at the beginning.
    fn beside(&self, key: &DraftKey) -> Vec<(DraftId, &KeptDraft)> {
        let beside = self.unsent.drafts.iter().filter(|(_, kept)| kept.is_beside(key));
        let mut beside: Vec<_> = beside.map(|(id, kept)| (*id, kept)).collect();
        beside.sort_by_key(|(id, kept)| (kept.after, *id));
        beside
    }

    /// The messages that are set aside in the chat of `key`, in the order they were sent in.
    pub fn set_aside(&self, key: &DraftKey) -> Vec<SetAside<'_>> {
        let beside = self.beside(key).into_iter().map(|(_, kept)| kept);
        let of = beside.filter_map(|kept| {
            let (said, comments) = (&kept.written.draft, kept.written.comments.len());
            Some(SetAside { message: kept.waits.as_ref()?, said, tier: kept.written.tier, comments })
        });
        of.collect()
    }

    /// Whatever waits in the chat of `key` and can be taken back: what the engine has in its queue, and what is set
    /// aside.
    pub fn waiting_in(&self, key: &DraftKey) -> Vec<InboxItemId> {
        let queue = key.session.as_ref().and_then(|session| self.timeline(session)).map(|chat| chat.dock().queue());
        let queued = queue.into_iter().flatten().map(|queued| queued.id.clone());
        let aside = self.set_aside(key).into_iter().filter_map(|aside| InboxItemId::new(aside.message.as_str()).ok());
        queued.chain(aside).collect()
    }

    /// Whether the message `item` is set aside in the chat of `key`.
    pub fn is_set_aside(&self, key: &DraftKey, item: &InboxItemId) -> bool {
        self.beside_as(key, item).is_some()
    }

    pub(super) fn beside_as(&self, key: &DraftKey, item: &InboxItemId) -> Option<DraftId> {
        let is_it = |kept: &KeptDraft| kept.waits.as_ref().is_some_and(|message| message.as_str() == item.as_str());
        self.beside(key).into_iter().find(|(_, kept)| is_it(kept)).map(|(id, _)| id)
    }
}

impl SessionService {
    /// The first of those that are set aside in the chat of `key`.
    pub(super) fn first_beside(&self, key: &DraftKey) -> Option<DraftId> {
        self.snapshot.beside(key).first().map(|(id, _)| *id)
    }

    /// The message `item` that is set aside in the chat of `key` is in the composer now, with the model, the tier and
    /// everything else it was sent with, to go out from there; what the user has there is given back with
    /// [`Self::lower`]. `runs_on` is the model the composer shows. `None` when `item` is not set aside.
    pub fn lift(&mut self, key: &DraftKey, item: &InboxItemId, runs_on: Option<ModelPick>) -> Option<()> {
        let id = self.snapshot.beside_as(key, item)?;
        let kept = self.snapshot.unsent.drafts[&id].clone();
        let (tier, pick) = (kept.written.tier, kept.written.pick.clone());
        self.put_by(key, runs_on, Some((id, kept)));
        set(&mut self.snapshot.chosen_tiers, key, tier);
        set(&mut self.snapshot.picked_models, key, pick);
        self.take(id, key);
        Some(())
    }

    /// The composer of `key` says in `words` that the last turn is to go on, with the tier, the model and the agent that
    /// are seen there, whatever another window sent in the chat since; what the user has there is given back with
    /// [`Self::lower`]. `runs_on` is the model it shows. When it was the last thing that was said there and nobody heard
    /// of it, this is that message once more.
    pub fn lift_to_go_on(&mut self, key: &DraftKey, words: &str, runs_on: Option<ModelPick>) {
        let agent = self.snapshot.drafts.get(key).and_then(|draft| draft.agent.clone());
        // What is there may have a model of its own, and what is out of its way says none.
        let seen = self.snapshot.next_model(key).map(|(model, variant)| (model.clone(), variant.cloned()));
        let (model, variant) = seen.map_or((None, None), |(model, variant)| (Some(model), variant));
        let (tier, pick) =
            (self.snapshot.chosen_tiers.get(key).copied(), self.snapshot.picked_models.get(key).cloned());
        let is_it = |sent: &&SubmissionRecord| sent.is_unknown() && sent.confirmed.only_goes_on();
        let before = self.snapshot.latest_submission(key).filter(is_it);
        let made_of = before.map(|sent| sent.submission.message_id.clone());
        self.put_by(key, runs_on, None);
        set(&mut self.snapshot.chosen_tiers, key, tier);
        set(&mut self.snapshot.picked_models, key, pick);
        let mentions = vec![Mention { written: words.to_owned(), of: Mentioned::GoesOn }];
        let says = Draft { text: words.to_owned(), agent, model, variant, mentions, made_of, ..Draft::default() };
        self.snapshot.drafts.insert(key.clone(), says);
    }

    /// The composer of the new chat `key` says what `question` does, which the user pressed for and did not write. It goes
    /// out as the first message of any new chat does, whatever is chosen there for the next, on the model it was pressed
    /// with, and begins `chat`; what the user has there is given back with [`Self::lower`].
    pub fn lift_to_ask(&mut self, key: &DraftKey, question: Question, chat: SessionId) {
        self.put_by(key, None, None);
        self.snapshot.drafts.insert(key.clone(), question.draft());
        if let Some(lifted) = &mut self.lifted {
            (lifted.begins, lifted.asks) = (Some(chat), Some(question));
        }
    }

    /// What is in the composer of `key` is out of the way of `message`.
    fn put_by(&mut self, key: &DraftKey, runs_on: Option<ModelPick>, message: Option<(DraftId, KeptDraft)>) {
        let tier = self.snapshot.chosen_tiers.remove(key);
        let goes_on = self.goes_on_in(key, runs_on);
        let snapshot = &mut self.snapshot;
        self.lifted = Some(Lifted {
            key: key.clone(),
            goes_on,
            begins: None,
            asks: None,
            comes_back: None,
            message,
            draft: snapshot.drafts.remove(key),
            comments: snapshot.comments.remove(key),
            tier,
            pick: snapshot.picked_models.remove(key),
            before_edit: snapshot.aside.remove(key),
            back: self.back.remove(key),
            composer: self.typed.composers.remove(key),
            is_composing: self.composing.remove(key),
            latest: snapshot.latest.remove(key),
        });
    }

    /// What the chat of `key` goes on with, where nothing is chosen for the next message: with the tier of a new chat
    /// where nobody knows one, and on `runs_on` where nobody knows a model. What came back into its composer has a model of
    /// its own and is no message of the chat.
    fn goes_on_in(&self, key: &DraftKey, runs_on: Option<ModelPick>) -> GoesOn {
        let (model, variant) = match (self.snapshot.pressed_on(key), runs_on) {
            (Some((model, variant)), _) => (Some(model.clone()), variant.cloned()),
            (None, Some(on)) => (Some(on.model.engine_ref()), on.variant),
            (None, None) => (None, None),
        };
        GoesOn {
            tier: self.snapshot.tier(key).unwrap_or_default(),
            agent: self.agent_to_name(key, &Draft::default()).unwrap_or_else(|| ENGINE_AGENT.to_owned()),
            model,
            variant,
        }
    }

    /// The composer is as the user left it. The message that was [lifted](Self::lift) is on its way from here, or set
    /// aside as before when it did not go out. What was [asked](Self::lift_to_ask) stays there then for the user to send,
    /// unless they have something there. Returns the chat it begins otherwise, where it is in the composer if the sign-in
    /// is over that it was pressed under.
    pub fn lower(&mut self) -> Option<SessionId> {
        let lifted = self.lifted.take()?;
        let Lifted { key, begins, message, draft, comments, tier, pick, before_edit, back, composer, .. } = lifted;
        let comes_back = lifted.comes_back;
        let is_unasked = begins.is_some() && self.snapshot.drafts.contains_key(&key);
        let has_nothing = draft.as_ref().is_none_or(Draft::is_blank) && comments.is_none() && before_edit.is_none();
        let draft = if is_unasked && has_nothing { self.snapshot.drafts.remove(&key) } else { draft };
        // What was in the composer meanwhile was written down like any draft, and is none.
        if let Some(id) = self.typed.composers.get(&key).and_then(|of| self.snapshot.unsent.shown_in(of)) {
            self.snapshot.unsent.drafts.remove(&id);
        }
        if let Some((id, kept)) = message {
            if self.is_empty(&key) {
                self.snapshot.unsent.drafts.remove(&id);
            } else {
                self.snapshot.unsent.drafts.insert(id, KeptDraft { key: key.clone(), ..kept });
            }
        }
        let snapshot = &mut self.snapshot;
        set(&mut snapshot.drafts, &key, draft);
        set(&mut snapshot.comments, &key, comments);
        set(&mut snapshot.chosen_tiers, &key, tier);
        set(&mut snapshot.picked_models, &key, pick);
        set(&mut snapshot.aside, &key, before_edit);
        set(&mut self.back, &key, back);
        set(&mut self.typed.composers, &key, composer);
        if lifted.is_composing {
            self.composing.insert(key.clone());
        }
        if let Some(latest) = lifted.latest {
            snapshot.latest.insert(key.clone(), latest);
        }
        self.typed.given(key.clone());
        self.keep_draft(&key);
        self.snapshot.sync_outgoing_to_unsent();
        comes_back.into_iter().for_each(|id| self.was_of_another_sign_in(&id));
        begins.filter(|_| !is_unasked)
    }

    /// The user does not want the message `item` any more that is set aside in the chat of `key`. Where nobody knows
    /// whether an engine has it, that one is asked to let go of it. Whether it was set aside.
    pub fn withdraw_aside(&mut self, key: &DraftKey, item: &InboxItemId) -> bool {
        let Some(id) = self.snapshot.beside_as(key, item) else { return false };
        let Some(kept) = self.snapshot.unsent.drafts.remove(&id) else { return false };
        for repeated in &kept.written.back {
            if !self.is_unwanted(&repeated.message) {
                self.snapshot.submissions.remove(&repeated.message);
                self.release_unused_latest(&repeated.message);
            }
        }
        self.release_attachments(&kept.key);
        self.snapshot.sync_outgoing_to_unsent();
        true
    }
}
