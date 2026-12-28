//! What an account sent that is not here any more and an engine may have in its queue still. That queue is on the disk
//! and outlives every engine, and the next turn of a chat carries out what waits there, whoever is signed in and pays by
//! then. So each of these messages is taken out of it before anything else goes to its chat. What they say is in their
//! chat to be sent since the account changed, and only the user sends it.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{EngineGeneration, InboxItemId, MessageId, SessionId};

use crate::outgoing::{
    OutgoingPlace, OutgoingRecord, OutgoingStep, OutgoingWish, OutgoingWorld, QueuedProbe, backoff_ms,
};
use crate::{EngineControl, EngineControlPort, PromptReconcilePort, SessionService, Snapshot, SubmissionRecord};

/// The messages of one chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Left {
    pub(crate) messages: BTreeSet<MessageId>,
    /// The engine that is taking them out now.
    pub(crate) asked: Option<EngineGeneration>,
    failures: u32,
    pub(crate) retry_at_ms: Option<u64>,
}

impl Left {
    /// `messages`, which no engine was asked for since the account changed.
    pub(crate) fn of(messages: BTreeSet<MessageId>) -> Self {
        Self { messages, ..Self::default() }
    }

    /// None starts for them: whatever is to go to `chat` has one start, and nothing carries them out before that. What is
    /// still being handed over ends first.
    pub(crate) fn step(
        &self,
        chat: &SessionId,
        records: &BTreeMap<MessageId, OutgoingRecord>,
        world: &OutgoingWorld<'_>,
    ) -> Option<OutgoingStep> {
        let is_due = self.asked.is_none() && self.retry_at_ms.is_none_or(|due| due <= world.now_ms);
        let is_out = !self.messages.iter().any(|id| records.get(id).is_some_and(OutgoingRecord::is_being_sent));
        let engine = world.current_engine.filter(|_| is_due && is_out)?.generation;
        Some(OutgoingStep::TakeOut { chat: chat.clone(), engine })
    }

    pub(crate) const fn begins(&mut self, engine: EngineGeneration) {
        self.asked = Some(engine);
    }

    pub(crate) const fn retries(&mut self) {
        self.retry_at_ms = None;
    }
}

/// What became of the messages that were to be [taken out](take_out).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TakenOut {
    /// The engine was at them before: they are in the chat.
    pub arrived: Vec<MessageId>,
    /// No engine has them.
    pub gone: Vec<MessageId>,
}

/// Has the engine let go of those of `messages` that wait in its queue for `chat`. `None` while one may be there still, or
/// it does not say.
pub fn take_out(
    prompts: &dyn PromptReconcilePort,
    control: &dyn EngineControlPort,
    chat: &SessionId,
    messages: &BTreeSet<MessageId>,
) -> Option<TakenOut> {
    let mut taken = TakenOut::default();
    for id in messages {
        let mut place = prompts.probe_queued(chat, id);
        if place == QueuedProbe::StillQueued {
            let item = InboxItemId::new(id.as_str()).ok()?;
            // Where it is then says more than the answer.
            control.control(&EngineControl::CancelQueued { session: chat.clone(), item }).ok();
            place = prompts.probe_queued(chat, id);
        }
        match place {
            QueuedProbe::Delivered => taken.arrived.push(id.clone()),
            QueuedProbe::Absent => taken.gone.push(id.clone()),
            QueuedProbe::StillQueued | QueuedProbe::StillUnknown => return None,
        }
    }
    Some(taken)
}

impl Snapshot {
    /// Whether anything an engine has or is to have is not where it stays.
    pub fn has_a_next_step(&self) -> bool {
        !self.outgoing.is_empty() || !self.engines.left.is_empty()
    }

    /// What is to be [taken out](take_out) of the queue of `chat`.
    pub fn left_in(&self, chat: &SessionId) -> BTreeSet<MessageId> {
        self.engines.left.get(chat).map(|left| left.messages.clone()).unwrap_or_default()
    }

    /// Everything an engine may have is left there: what it took, what nobody knows the outcome of, and what a later
    /// message or a draft says of such a one. A command goes by no id.
    fn leaves_what_an_engine_may_have(&mut self) {
        let may_be_there = |rec: &&OutgoingRecord| {
            let had_one = matches!(rec.place, OutgoingPlace::Here { prior_engine: Some(_) });
            !rec.is_with_none() || had_one || rec.is_unclear || rec.from_restart
        };
        let is_unknown = |sent: &&SubmissionRecord| sent.is_unknown();
        let sent = self.outgoing.values().filter(may_be_there).map(|rec| &rec.submission);
        let sent = sent.chain(self.submissions.values().filter(is_unknown).map(|sent| &sent.submission));
        let said = self.outgoing.values().flat_map(|rec| &rec.unclear);
        let said = said.chain(self.submissions.values().flat_map(|sent| &sent.unclear));
        let sent = sent.chain(said.map(|earlier| &earlier.submission)).chain(self.unsent.unknown_in_drafts());
        let is_over = |id: &MessageId| self.is_admitted(id) && !self.outgoing.contains_key(id);
        let mut left: BTreeMap<_, _> =
            self.engines.left.iter().map(|(chat, had)| (chat, had.messages.clone())).collect();
        for sent in sent.filter(|sent| !self.commands.contains_key(&sent.message_id) && !is_over(&sent.message_id)) {
            if let Some(chat) = &sent.session_id {
                left.entry(chat).or_default().insert(sent.message_id.clone());
            }
        }
        // Whatever was asked for them is an engine of the account before.
        self.engines.left = left.into_iter().map(|(chat, messages)| (chat.clone(), Left::of(messages))).collect();
    }
}

impl SessionService {
    /// Another account is here, or none: nothing the one before sent goes on. What was not begun is in its draft again,
    /// whole, and what an engine may have of it is [left there](Snapshot::leaves_what_an_engine_may_have).
    pub(crate) fn nothing_was_sent_for_this_account(&mut self) {
        self.snapshot.leaves_what_an_engine_may_have();
        let ids: Vec<MessageId> = self.snapshot.outgoing.keys().cloned().collect();
        for id in ids {
            // What is being handed over ends with its own answer.
            let is_over =
                |rec: &&OutgoingRecord| !matches!(rec.place, OutgoingPlace::Going { .. }) || !rec.is_being_sent();
            let Some(rec) = self.snapshot.outgoing.get(&id).filter(is_over) else { continue };
            if rec.wish == OutgoingWish::Drop {
                self.finish_outgoing_drop(&id);
                continue;
            }
            let is_news = rec.wish != OutgoingWish::BackToDraft && (rec.from_restart || !rec.is_in_draft());
            self.returned_queued.extend(is_news.then(|| rec.key.clone()));
            self.finish_outgoing_return_to_draft(&id);
        }
    }

    /// The engine of `engine` was asked for what is left in `chat` and `taken` is what became of it.
    pub(crate) fn settle_taken_out(
        &mut self,
        chat: &SessionId,
        engine: EngineGeneration,
        taken: Option<TakenOut>,
        now_ms: u64,
    ) {
        let left = &mut self.snapshot.engines.left;
        let Some(of_chat) = left.get_mut(chat).filter(|left| left.asked == Some(engine)) else { return };
        of_chat.asked = None;
        let Some(TakenOut { arrived, gone }) = taken else {
            of_chat.failures = of_chat.failures.saturating_add(1);
            of_chat.retry_at_ms = Some(now_ms.saturating_add(backoff_ms(of_chat.failures)));
            return;
        };
        left.remove(chat);
        for id in &arrived {
            self.settle_seen(id);
            self.settle_outgoing_delivered(id);
        }
        for id in &gone {
            // One that was sent again since goes out now, or is asked for as before.
            if self.snapshot.outgoing.get(id).is_some_and(|rec| !rec.is_in_draft()) {
                continue;
            }
            // It is a draft like any other.
            self.snapshot.outgoing.remove(id);
            self.snapshot.submissions.remove(id);
            self.release_unused_latest(id);
        }
        self.snapshot.unsent.are_known_to_be_nowhere(&gone);
        self.keep_drafts();
    }
}
