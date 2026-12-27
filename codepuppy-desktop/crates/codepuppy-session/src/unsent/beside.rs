//! A message that came back while something newer was written is set aside: it is seen beside the composer and stays
//! there until the user sends it, as it was sent the first time, or takes it away. What is in the composer meanwhile is
//! the user's, and neither of the two touches it.

use codepuppy_contracts::entities::{InboxItemId, MessageId};
use codepuppy_contracts::permissions::PermissionTier;

use super::{Composer, DraftId, KeptDraft, set};
use crate::on_its_way::Repeated;
use crate::outgoing::OutgoingWish;
use crate::{Draft, DraftKey, ModelPick, ReviewComment, SessionService, Snapshot, unsent};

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
#[derive(Debug)]
#[must_use = "the composer is given back with `SessionService::lower`"]
pub struct Lifted {
    key: DraftKey,
    /// The message, which is as it was if it does not go out after all.
    id: DraftId,
    kept: KeptDraft,
    draft: Option<Draft>,
    comments: Option<Vec<ReviewComment>>,
    tier: Option<PermissionTier>,
    pick: Option<ModelPick>,
    before_edit: Option<unsent::Aside>,
    back: Option<Vec<Repeated>>,
    composer: Option<Composer>,
    is_composing: bool,
    latest: Option<MessageId>,
    /// The tier and the model the composer showed.
    shown: (Option<PermissionTier>, Option<ModelPick>),
}

impl KeptDraft {
    /// Whether it is set aside in the chat of `key`: every window on a chat shows it, and a new chat those of the new
    /// ones whose window was closed as well.
    fn is_beside(&self, key: &DraftKey) -> bool {
        let is_here = match &key.session {
            Some(session) => self.key.session.as_ref() == Some(session),
            None => self.key == *key || self.key.session.is_none() && self.is_left,
        };
        self.waits && is_here
    }

    /// The message it is.
    fn message(&self) -> Option<&MessageId> {
        let own = self.written.back.last().map(|own| &own.message);
        own.or_else(|| self.after.as_ref().map(|press| &press.id))
    }
}

impl Snapshot {
    /// Those that are set aside in the chat of `key`, the one sent first at the beginning.
    fn beside(&self, key: &DraftKey) -> Vec<(DraftId, &KeptDraft)> {
        let beside = self.unsent.drafts.iter().filter(|(_, kept)| kept.is_beside(key));
        let mut beside: Vec<_> = beside.map(|(id, kept)| (*id, kept)).collect();
        beside.sort_by_key(|(id, kept)| (&kept.after, *id));
        beside
    }

    /// The messages that are set aside in the chat of `key`, in the order they were sent in.
    pub fn set_aside(&self, key: &DraftKey) -> Vec<SetAside<'_>> {
        let beside = self.beside(key).into_iter().map(|(_, kept)| kept);
        let of = beside.filter_map(|kept| {
            let (said, comments) = (&kept.written.draft, kept.written.comments.len());
            Some(SetAside { message: kept.message()?, said, tier: kept.written.tier, comments })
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

    fn beside_as(&self, key: &DraftKey, item: &InboxItemId) -> Option<DraftId> {
        let is_it = |kept: &KeptDraft| kept.message().is_some_and(|message| message.as_str() == item.as_str());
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
    pub fn lift(&mut self, key: &DraftKey, item: &InboxItemId, runs_on: Option<ModelPick>) -> Option<Lifted> {
        let id = self.snapshot.beside_as(key, item)?;
        let kept = self.snapshot.unsent.drafts[&id].clone();
        let snapshot = &mut self.snapshot;
        let shown = (snapshot.tier(key), runs_on);
        let lifted = Lifted {
            key: key.clone(),
            id,
            draft: snapshot.drafts.remove(key),
            comments: snapshot.comments.remove(key),
            tier: snapshot.chosen_tiers.remove(key),
            pick: snapshot.picked_models.remove(key),
            before_edit: snapshot.aside.remove(key),
            back: self.back.remove(key),
            composer: self.typed.composers.remove(key),
            is_composing: self.composing.remove(key),
            latest: snapshot.latest.remove(key),
            shown,
            kept,
        };
        set(&mut snapshot.chosen_tiers, key, lifted.kept.written.tier);
        set(&mut snapshot.picked_models, key, lifted.kept.written.pick.clone());
        self.take(id, key);
        Some(lifted)
    }

    /// The composer is as the user left it. The message that was [lifted](Self::lift) is on its way from here, or set
    /// aside as before when it did not go out. The tier and the model it went with are its own: what is written next
    /// goes on with those the composer showed, and with the tier of a new chat where it showed none.
    pub fn lower(&mut self, lifted: Lifted) {
        let Lifted { key, id, kept, draft, comments, mut tier, mut pick, before_edit, back, composer, .. } = lifted;
        let has_gone = self.is_empty(&key);
        if has_gone {
            let (shown_tier, runs_on) = lifted.shown;
            let shown = shown_tier.unwrap_or_default();
            tier = tier.or(kept.written.tier.filter(|own| *own != shown).map(|_| shown));
            let went_on = (kept.written.draft.model.as_ref(), kept.written.draft.variant.as_ref());
            let is_another = |pick: &ModelPick| (Some(&pick.model.engine_ref()), pick.variant.as_ref()) != went_on;
            let has_its_own = draft.as_ref().is_some_and(|draft| draft.model.is_some());
            pick = pick.or_else(|| runs_on.filter(|runs_on| !has_its_own && is_another(runs_on)));
            self.snapshot.unsent.drafts.remove(&id);
        } else {
            self.snapshot.unsent.drafts.insert(id, KeptDraft { key: key.clone(), ..kept });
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
    }

    /// The user does not want the message `item` any more that is set aside in the chat of `key`. Where nobody knows
    /// whether an engine has it, that one is asked to let go of it. Whether it was set aside.
    pub fn withdraw_aside(&mut self, key: &DraftKey, item: &InboxItemId) -> bool {
        let Some(id) = self.snapshot.beside_as(key, item) else { return false };
        let Some(kept) = self.snapshot.unsent.drafts.remove(&id) else { return false };
        for repeated in &kept.written.back {
            if !self.set_outgoing_wish(&repeated.message, OutgoingWish::Drop) {
                self.snapshot.submissions.remove(&repeated.message);
                self.release_unused_latest(&repeated.message);
            }
        }
        self.release_attachments(&kept.key);
        self.snapshot.sync_outgoing_to_unsent();
        true
    }
}
