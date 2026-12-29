//! A message that waits and that the user goes on writing. It comes back by the one way every message does
//! ([`SessionService::finish_outgoing_return_to_draft`]), once no engine has it, and goes on in the composer it was taken
//! back in, whatever is written there. What only the engine knows, like what a command left in its queue, is a message of
//! this application first: so nothing of it is lost on the way, whatever becomes of the engine or of this run.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, InboxItemId, MessageId, SessionId};
use codepuppy_contracts::ports::TimestampedIdMint;
use codepuppy_contracts::session::PromptSubmissionSnapshot;

use super::{DraftId, KeptDraft, PersistedOutgoing, Written};
use crate::comments::said_with_lines;
use crate::composer::mention_parts;
use crate::left_by_another::left_by;
use crate::on_its_way::Repeated;
use crate::outgoing::{OutgoingPlace, OutgoingRecord, OutgoingWish};
use crate::prompt::address_in;
use crate::service::PreparedPrompt;
use crate::{Draft, DraftKey, Press, QueuedPrompt, SessionService, Snapshot, SubmissionRecord};

impl Snapshot {
    /// Whether an engine may have the message `id` that came back: it is asked for still, or nobody knows.
    fn may_have_arrived(&self, id: &MessageId) -> bool {
        self.outgoing.contains_key(id) || self.submissions.get(id).is_some_and(SubmissionRecord::is_unknown)
    }

    /// What the user typed for the command that left `id` in the queue of `chat`, if one of theirs did.
    fn typed_for(&mut self, chat: &SessionId, id: &MessageId) -> Option<PersistedOutgoing> {
        if TimestampedIdMint::is_formed_here(id.as_str()) {
            return None;
        }
        let command = left_by(self.commands.iter().filter(|(_, of)| &of.chat == chat), id)?;
        // The engine may not have answered yet that it took the command in. It did, and what it made is this.
        let going = self.outgoing.get_mut(&command).map(|rec| {
            rec.has_begun = true;
            PersistedOutgoing::from_record(rec)
        });
        self.commands[&command].said.as_deref().cloned().or(going)
    }
}

impl SessionService {
    /// The user goes on writing the message `item` that waits in the chat of `key`, which works in `directory`. One that is
    /// set aside is in the composer there at once and any other as soon as no engine has it. One an engine was at first
    /// is in the chat, and in no composer.
    pub fn take_back_waiting(&mut self, key: &DraftKey, item: &InboxItemId, directory: CanonicalDirectory) {
        if self.goes_on_from_beside(key, item) {
            return self.snapshot.sync_outgoing_to_unsent();
        }
        let Ok(id) = MessageId::new(item.as_str()) else { return };
        if !self.snapshot.outgoing.contains_key(&id)
            && let Some(rec) = self.as_it_waits(key, &id, directory)
        {
            self.snapshot.outgoing.insert(id.clone(), rec);
        }
        self.set_outgoing_wish(&id, OutgoingWish::BackToDraft);
        let Some(rec) = self.snapshot.outgoing.get_mut(&id).filter(|rec| !rec.is_given_up()) else { return };
        rec.is_to_edit = true;
        let (from, place) = (rec.key.clone(), rec.place);
        self.is_sent_from(&from, key, |message| message == &id);
        self.files_go_along(&from, key);
        if place == (OutgoingPlace::Here { prior_engine: None }) {
            self.finish_outgoing_return_to_draft(&id);
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// The message `id` that waits in the queue of the chat of `key` and that nobody here sent: as the user typed it where a
    /// command left it there, and else as the engine has it. One that was sent from here may be known better later.
    fn as_it_waits(&mut self, key: &DraftKey, id: &MessageId, directory: CanonicalDirectory) -> Option<OutgoingRecord> {
        let session = self.snapshot.session_of(key)?;
        let mut queue = self.snapshot.timeline(&session)?.dock().queue().iter();
        let queued = queue.find(|queued| queued.id.as_str() == id.as_str())?.clone();
        let of = match self.snapshot.typed_for(&session, id) {
            Some(typed) => typed.into_record(),
            None => {
                let mut of = self.as_the_engine_has_it(key, id, queued, directory);
                if self.snapshot.engines.unread.is_some() && TimestampedIdMint::is_formed_here(id.as_str()) {
                    self.is_given_back(&session, &mut of);
                }
                of
            }
        };
        let engine = self.snapshot.engines.last().unwrap_or_else(|| EngineGeneration::new(1));
        let mut rec = OutgoingRecord {
            key: key.clone(),
            place: OutgoingPlace::There { engine },
            wish: OutgoingWish::None,
            is_unclear: false,
            // Whatever it runs on, it is not to go out.
            model_decided: true,
            from_restart: false,
            disk_dirty: true,
            ..of
        };
        (rec.submission.message_id, rec.submission.session_id) = (id.clone(), Some(session));
        Some(rec)
    }

    pub(crate) fn as_the_engine_has_it(
        &mut self,
        key: &DraftKey,
        id: &MessageId,
        QueuedPrompt { text, files, delivery, .. }: QueuedPrompt,
        directory: CanonicalDirectory,
    ) -> OutgoingRecord {
        let (said, lines) = said_with_lines(&text, id);
        let comments = self.claims_again(lines);
        let files: Vec<_> = files.iter().collect();
        let confirmed = Draft::of_message(said.to_owned(), &files, |path| address_in(&directory, path));
        let of_files = confirmed.parts().into_iter().chain(mention_parts(said, &confirmed.mentions));
        let submission = PromptSubmissionSnapshot {
            message_id: id.clone(),
            session_id: None,
            directory,
            delivery,
            text: said.to_owned(),
            parts: of_files.chain(comments.part()).collect(),
            agent: None,
            tier: None,
            model: None,
            variant: None,
        };
        OutgoingRecord::from_prepared(&PreparedPrompt {
            key: key.clone(),
            pressed: Press::default(),
            whose: self.whose_is_pressed_now(),
            submission,
            confirmed,
            starts_chat: false,
            commands: BTreeMap::new(),
            ends_edit: false,
            comments,
            repeats: Vec::new(),
            unclear: Vec::new(),
            there: BTreeSet::new(),
            is_unclear: false,
        })
    }

    /// The message `item` goes on in the composer of `key`, if it is set aside in that chat.
    pub(crate) fn goes_on_from_beside(&mut self, key: &DraftKey, item: &InboxItemId) -> bool {
        let beside = self.snapshot.beside_as(key, item);
        beside.map(|id| self.goes_into(id, key)).is_some()
    }

    /// The draft `id` goes on in the composer of `key`: as it is where nothing is written and no message edited, and else as
    /// a part of what is there. What is chosen there stays chosen. It goes behind that, where the user writes on. Only
    /// where an engine may have it after all do its words stand at the beginning, by which they are known should it say so.
    fn goes_into(&mut self, id: DraftId, key: &DraftKey) {
        if self.is_empty(key) && !self.snapshot.aside.contains_key(key) {
            self.take(id, key);
            return self.release_attachments(key);
        }
        let Some(KeptDraft { key: from, written, .. }) = self.snapshot.unsent.drafts.remove(&id) else { return };
        let back: Vec<MessageId> = written.back.iter().map(|back| back.message.clone()).collect();
        if back.iter().any(|message| self.snapshot.may_have_arrived(message)) {
            self.is_sent_from(&from, key, |message| back.contains(message));
            self.goes_before(written, key);
        } else {
            for message in &back {
                self.snapshot.submissions.remove(message);
                self.release_unused_latest(message);
            }
            let Written { draft, comments, .. } = written;
            self.comments_come_back(key, comments, false);
            let said = Draft { agent: None, model: None, variant: None, ..draft };
            self.edit_draft(key.clone(), |now| now.goes_on_with(said));
        }
        self.files_go_along(&from, key);
    }

    /// What was `written` before goes before what is in the composer of `key`, with the messages that came back into it.
    pub(crate) fn goes_before(&mut self, written: Written, key: &DraftKey) {
        let Written { draft, comments, back, .. } = written;
        self.comments_come_back(key, comments, true);
        self.back.entry(key.clone()).or_default().splice(..0, back.into_iter().map(Repeated::from));
        self.back.retain(|_, back| !back.is_empty());
        self.edit_draft(key.clone(), |now| now.put_before(draft));
    }
}
