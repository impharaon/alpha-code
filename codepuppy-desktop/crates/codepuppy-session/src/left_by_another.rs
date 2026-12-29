//! What an engine may have in its queue still that is not to be carried out: what an account sent that is not here any
//! more, and what the user removed or took back while no engine ran. That queue is on the disk and outlives every
//! engine, and the next turn of a chat carries out what waits there, whoever is signed in and pays by then. So all of it
//! is taken out before anything else goes to its chat. What another account wrote is in that chat to be sent since the
//! account changed, and only the user sends it.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{AccountId, EngineGeneration, InboxItemId, MessageId, SessionId};
use codepuppy_contracts::session::PromptSubmissionSnapshot;
use serde::{Deserialize, Serialize};

use crate::dock::InboxEvent;
use crate::outgoing::{
    OutgoingPlace, OutgoingRecord, OutgoingStep, OutgoingWish, OutgoingWorld, QueuedProbe, backoff_ms,
};
use crate::service::probe_submission;
use crate::unsent::UnsentTexts;
use crate::{
    CommandSent, DomainError, EngineControl, EngineControlPort, PromptReconcilePort, ReconcileOutcome, SentCommand,
    SessionService, Snapshot, SubmissionRecord,
};

/// What is left in one chat.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Left {
    /// What waits by its name, which is the engine's own for what a command made.
    pub(crate) messages: BTreeSet<MessageId>,
    /// Another account sent whatever waits there, also what the engine named itself.
    #[serde(default)]
    is_of_another: bool,
    /// Those of the messages that a command made.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    made: BTreeSet<MessageId>,
    /// The commands that went there.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    commands: BTreeMap<MessageId, CommandSent>,
    /// The engine that is taking it out now.
    #[serde(skip)]
    pub(crate) asked: Option<EngineGeneration>,
    #[serde(skip)]
    failures: u32,
    #[serde(skip)]
    pub(crate) retry_at_ms: Option<u64>,
}

impl Left {
    /// The same as if no engine had been asked for it.
    pub(crate) fn unasked(&self) -> Self {
        let Self { messages, is_of_another, made, commands, .. } = self.clone();
        Self { messages, is_of_another, made, commands, ..Self::default() }
    }

    pub(crate) fn commands_mut(&mut self) -> impl Iterator<Item = &mut CommandSent> {
        self.commands.values_mut()
    }

    pub(crate) fn goes_on_with(&mut self, earlier: Self) {
        self.messages.extend(earlier.messages);
        self.is_of_another |= earlier.is_of_another;
        self.made.extend(earlier.made);
        self.commands.extend(earlier.commands);
    }

    /// None starts for it: whatever is to go to `chat` has one start, and nothing carries it out before that. What is
    /// still being handed over ends first.
    pub(crate) fn step(
        &self,
        chat: &SessionId,
        records: &BTreeMap<MessageId, OutgoingRecord>,
        world: &OutgoingWorld<'_>,
    ) -> Option<OutgoingStep> {
        let is_due = self.asked.is_none() && self.retry_at_ms.is_none_or(|due| due <= world.now_ms);
        let is_out =
            !records.values().any(|rec| rec.submission.session_id.as_ref() == Some(chat) && rec.is_being_sent());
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

/// What is to be [taken out](take_out) of the queue of a chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToTakeOut {
    pub messages: BTreeSet<MessageId>,
    /// With them goes whatever the engine named itself.
    pub is_all: bool,
}

/// What became of what was to be [taken out](take_out). The default is that of an engine that did not say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TakenOut {
    /// The engine was at these messages before: they are in the chat.
    pub arrived: Vec<MessageId>,
    /// No engine has these.
    pub gone: Vec<MessageId>,
    /// What commands made and waited there, by the names the engine gave it.
    pub made: Vec<MessageId>,
    /// A request to sum the chat up waited there and is gone.
    pub has_no_summary: bool,
    /// Nothing of it can be there any more.
    pub is_all: bool,
}

/// Has the engine let go of what waits in its queue for `chat` and is not to be carried out. Where that is all there is,
/// nobody has sent anything there since.
pub fn take_out(
    prompts: &dyn PromptReconcilePort,
    control: &dyn EngineControlPort,
    chat: &SessionId,
    ToTakeOut { messages, is_all }: &ToTakeOut,
) -> TakenOut {
    let lets_go = |id: &MessageId| {
        let place = prompts.probe_queued(chat, id);
        let Some(item) = InboxItemId::new(id.as_str()).ok().filter(|_| place == QueuedProbe::StillQueued) else {
            return place;
        };
        // Where it is then says more than the answer.
        control.control(&EngineControl::CancelQueued { session: chat.clone(), item }).ok();
        prompts.probe_queued(chat, id)
    };
    let waits = if *is_all { prompts.made_in_queue(chat) } else { Some(Vec::new()) };
    let mut taken = TakenOut { is_all: waits.is_some(), ..TakenOut::default() };
    let (made, summaries): (Vec<_>, Vec<_>) = waits.unwrap_or_default().into_iter().partition(|(_, is_made)| *is_made);
    taken.made = made.into_iter().map(|(id, _)| id).collect();
    let messages: BTreeSet<_> = messages.iter().chain(&taken.made).cloned().collect();
    for id in messages {
        match lets_go(&id) {
            QueuedProbe::Delivered => taken.arrived.push(id),
            QueuedProbe::Absent => taken.gone.push(id),
            QueuedProbe::StillQueued | QueuedProbe::StillUnknown => taken.is_all = false,
        }
    }
    for (id, _) in summaries {
        let place = lets_go(&id);
        taken.has_no_summary |= place == QueuedProbe::Absent;
        taken.is_all &= matches!(place, QueuedProbe::Absent | QueuedProbe::Delivered);
    }
    taken
}

/// The read-only check of a message nobody knows the outcome of. One that is left there is asked for by where it is: that
/// an engine has it says nothing while it is still to be taken out of the queue, and in its chat it was carried out.
#[derive(Clone, Debug)]
pub struct LookUp {
    submission: PromptSubmissionSnapshot,
    command: Option<SentCommand>,
    is_left: bool,
}

/// What a [`LookUp`] found, for [`SessionService::settle_look_up`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookedUp {
    Sent(ReconcileOutcome),
    Left(QueuedProbe),
}

impl LookUp {
    pub fn ask(&self, ports: &dyn PromptReconcilePort) -> LookedUp {
        let Self { submission, command, is_left } = self;
        match submission.session_id.as_ref().filter(|_| *is_left) {
            Some(chat) => LookedUp::Left(ports.probe_queued(chat, &submission.message_id)),
            None => LookedUp::Sent(probe_submission(ports, submission, command.as_ref())),
        }
    }
}

impl LookedUp {
    /// Whether the message arrived.
    pub fn is_accepted(self) -> bool {
        matches!(self, Self::Sent(ReconcileOutcome::Accepted) | Self::Left(QueuedProbe::Delivered))
    }
}

/// Which of the `commands` of a chat left `id` in its queue: what was not there before a command, and was before the next
/// one, is of that one.
pub(crate) fn left_by<'a>(
    commands: impl Iterator<Item = (&'a MessageId, &'a CommandSent)>,
    id: &MessageId,
) -> Option<MessageId> {
    let since = commands.filter(|(_, command)| !command.sent.had(id.as_str()));
    since.max_by_key(|(_, command)| command.pressed).map(|(command, _)| command.clone())
}

impl Snapshot {
    /// What is to be asked for `sent` now.
    pub fn look_up(&self, sent: &SubmissionRecord) -> LookUp {
        let id = &sent.submission.message_id;
        LookUp {
            submission: sent.submission.clone(),
            command: self.command_of(id).cloned(),
            is_left: self.engines.is_left(id),
        }
    }

    /// Whether anything an engine has or is to have is not where it stays.
    pub fn has_a_next_step(&self) -> bool {
        !self.outgoing.is_empty() || !self.engines.left.is_empty()
    }

    /// What is to be [taken out](take_out) of the queue of `chat`.
    pub fn left_in(&self, chat: &SessionId) -> ToTakeOut {
        let left = self.engines.left.get(chat);
        left.map(|left| ToTakeOut { messages: left.messages.clone(), is_all: left.is_of_another }).unwrap_or_default()
    }

    /// The user removed the message `rec` or goes on writing it, and no engine is asked for it any more. The next one lets
    /// go of it first if the last one had it, and of what it says again.
    pub(crate) fn is_left_in_the_queue(&mut self, rec: &OutgoingRecord) {
        let Some(chat) = rec.submission.session_id.clone() else { return };
        let own = rec.may_be_with_an_engine().then_some(&rec.submission);
        let sent = own.into_iter().chain(rec.unclear.iter().map(|sent| &sent.submission));
        let sent: Vec<_> = sent.map(|sent| &sent.message_id).filter(|id| !self.commands.contains_key(*id)).collect();
        for id in sent {
            if let (Some(timeline), Ok(id)) = (self.timelines.get_mut(&chat), InboxItemId::new(id.as_str())) {
                timeline.dock_mut().apply(InboxEvent::Cancelled { id });
            }
            self.engines.left.entry(chat.clone()).or_default().messages.insert(id.clone());
        }
    }

    /// Nothing waits in `chat` once it is at rest, so what the commands there said is asked for no more.
    pub(crate) fn forgets_what_was_carried_out(&mut self, chat: &SessionId) {
        if self.timelines.get(chat).is_some_and(|timeline| !timeline.may_wait()) {
            self.commands.values_mut().filter(|of| &of.chat == chat).for_each(|of| of.said = None);
        }
    }

    /// Everything an engine may have is left there: what it took, what nobody knows the outcome of, what a later message
    /// or a draft says of such a one, and what else can wait in a chat, by a name nobody here knows.
    fn leaves_what_an_engine_may_have(&mut self) {
        let is_unknown = |sent: &&SubmissionRecord| sent.is_unknown();
        let may_be_there = |rec: &&OutgoingRecord| rec.may_be_with_an_engine() || rec.from_restart;
        let sent = self.outgoing.values().filter(may_be_there).map(|rec| &rec.submission);
        let sent = sent.chain(self.submissions.values().filter(is_unknown).map(|sent| &sent.submission));
        let said = self.outgoing.values().flat_map(|rec| &rec.unclear);
        let said = said.chain(self.submissions.values().flat_map(|sent| &sent.unclear));
        let sent = sent.chain(said.map(|earlier| &earlier.submission)).chain(self.unsent.unknown_in_drafts());
        let is_over = |id: &MessageId| self.is_admitted(id) && !self.outgoing.contains_key(id);
        // Whatever was asked for it is an engine of the account before.
        let mut left: BTreeMap<_, _> =
            self.engines.left.iter().map(|(chat, had)| (chat.clone(), had.unasked())).collect();
        let at_work = self.timelines.iter().filter(|(_, timeline)| timeline.may_wait()).map(|(chat, _)| chat);
        let asked = self.commands.values().filter(|command| command.said.is_some()).map(|command| &command.chat);
        for chat in at_work.chain(asked).chain(&self.unsent.summaries) {
            left.entry(chat.clone()).or_default();
        }
        for sent in sent.filter(|sent| !is_over(&sent.message_id)) {
            let Some(chat) = &sent.session_id else { continue };
            let of_chat = left.entry(chat.clone()).or_default();
            if !self.commands.contains_key(&sent.message_id) {
                of_chat.messages.insert(sent.message_id.clone());
            }
        }
        left.values_mut().for_each(|left| left.is_of_another = true);
        for (id, command) in self.commands.iter_mut().filter(|(_, command)| command.may_run) {
            if let Some(left) = left.get_mut(&command.chat) {
                left.commands.insert(id.clone(), command.clone());
            }
            command.said = None;
        }
        self.unsent.summaries.clear();
        self.engines.left = left;
    }
}

/// What this run knows of who is signed in, and so of whose the messages of an earlier one are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AccountSeen {
    #[default]
    NotYet,
    /// The sign-in is there and could not be read.
    Unread,
    /// Who that is, or that it is nobody.
    Known,
}

impl OutgoingRecord {
    /// Whether an engine has or had it, as far as anybody knows. What an earlier run handed over may have arrived.
    fn may_be_with_an_engine(&self) -> bool {
        let is_or_was_there = match self.place {
            OutgoingPlace::Here { prior_engine } => prior_engine.is_some(),
            _ => self.from_restart || !self.is_with_none(),
        };
        is_or_was_there || self.is_unclear
    }
}

impl SessionService {
    /// It is known from now on that `account` is signed in, or nobody. What another one sent before the application was
    /// started does not go on for it, and what was written in this run already does.
    pub(crate) fn account_is(&mut self, account: Option<AccountId>) {
        if std::mem::replace(&mut self.account_seen, AccountSeen::Known) == AccountSeen::Known {
            return;
        }
        if self.snapshot.unsent.account != account {
            self.nothing_was_sent_for_this_account(|rec| rec.from_restart || rec.is_of_unread);
        }
        self.snapshot.outgoing.values_mut().for_each(|rec| rec.is_of_unread = false);
        self.snapshot.unsent.account = account;
    }

    /// Somebody may be signed in, and nobody can read who. What an earlier run sent goes on waiting for whoever it is, and
    /// what is written in this run goes its way.
    pub(crate) fn account_unread(&mut self) {
        if self.account_seen == AccountSeen::Known {
            return;
        }
        self.account_seen = AccountSeen::Unread;
        for rec in self.snapshot.outgoing.values_mut().filter(|rec| rec.from_restart) {
            rec.is_of_unread = true;
        }
    }

    /// Another account is here from now on, or none: nothing the one before sent goes on. The first one a run knows of
    /// is no other one for having been read.
    pub(crate) fn account_changed(&mut self, account: Option<AccountId>) {
        if self.account_seen != AccountSeen::Known {
            return self.account_is(account);
        }
        self.nothing_was_sent_for_this_account(|_| true);
        self.nothing_goes_on_by_itself();
        self.snapshot.unsent.account = account;
    }

    /// What an earlier run kept, as it is for the account that is known by now.
    pub(crate) fn for_this_account(&mut self, texts: UnsentTexts) -> UnsentTexts {
        let account = &self.snapshot.unsent.account;
        if self.account_seen != AccountSeen::Known || texts.account == *account {
            return texts;
        }
        let mut earlier = Self::default();
        earlier.unsent_read(texts);
        earlier.account_is(account.clone());
        earlier.snapshot.sync_outgoing_to_unsent();
        self.returned_queued.append(&mut earlier.returned_queued);
        earlier.snapshot.unsent
    }

    /// What was not begun of what another one `sent` is in its draft again, whole, and what an engine may have of it is
    /// [left there](Snapshot::leaves_what_an_engine_may_have).
    fn nothing_was_sent_for_this_account(&mut self, sent: impl Fn(&OutgoingRecord) -> bool) {
        self.snapshot.leaves_what_an_engine_may_have();
        let ids: Vec<MessageId> = self.snapshot.outgoing.keys().cloned().collect();
        for id in ids {
            // What is being handed over ends with its own answer.
            let is_over =
                |rec: &&OutgoingRecord| !matches!(rec.place, OutgoingPlace::Going { .. }) || !rec.is_being_sent();
            let Some(rec) = self.snapshot.outgoing.get(&id).filter(is_over).filter(|rec| sent(rec)) else { continue };
            if rec.wish == OutgoingWish::Drop {
                self.finish_outgoing_drop(&id);
                continue;
            }
            let is_news = rec.wish != OutgoingWish::BackToDraft && (rec.from_restart || !rec.is_in_draft());
            self.returned_queued.extend(is_news.then(|| rec.key.clone()));
            self.finish_outgoing_return_to_draft(&id);
        }
    }

    /// Applies what was found of `id`. One that is left and in its chat by now is none to be taken out. While it waits in
    /// the queue only [what is taken out](Self::settle_taken_out) decides, without another press, and an engine that
    /// answers is asked for that now.
    pub fn settle_look_up(&mut self, id: &MessageId, found: LookedUp) -> Result<ReconcileOutcome, DomainError> {
        let place = match found {
            LookedUp::Sent(outcome) => return self.settle_reconcile_probe(id, outcome),
            LookedUp::Left(place) => place,
        };
        let of_id = self.snapshot.engines.left.values_mut().filter(|left| left.messages.contains(id));
        match place {
            QueuedProbe::Delivered => {
                of_id.for_each(|left| _ = left.messages.remove(id));
                self.is_in_its_chat(id);
                return Ok(ReconcileOutcome::Accepted);
            }
            QueuedProbe::StillQueued | QueuedProbe::Absent => of_id.for_each(Left::retries),
            QueuedProbe::StillUnknown => {}
        }
        Ok(ReconcileOutcome::StillUnknown)
    }

    /// The engine was at `id`.
    fn is_in_its_chat(&mut self, id: &MessageId) {
        self.settle_seen(id);
        self.settle_outgoing_delivered(id);
    }

    /// The engine of `engine` was asked for what is left in `chat` and `taken` is what became of it.
    pub(crate) fn settle_taken_out(
        &mut self,
        chat: &SessionId,
        engine: EngineGeneration,
        taken: TakenOut,
        now_ms: u64,
    ) {
        // What a command left there and the user took back before is a draft already.
        let drafts: BTreeSet<_> = taken.gone.iter().filter(|id| self.snapshot.is_in_a_draft(id)).cloned().collect();
        let left = &mut self.snapshot.engines.left;
        let Some(of_chat) = left.get_mut(chat).filter(|left| left.asked == Some(engine)) else { return };
        let TakenOut { arrived, gone, made, has_no_summary, is_all } = taken;
        self.dropped_summaries.extend(has_no_summary.then(|| chat.clone()));
        of_chat.asked = None;
        of_chat.messages.extend(made.iter().cloned());
        of_chat.made.extend(made);
        of_chat.messages.retain(|id| !arrived.contains(id) && !gone.contains(id));
        let made = gone.iter().filter(|id| of_chat.made.contains(*id) && !drafts.contains(*id));
        let back: Vec<_> = made.filter_map(|id| left_by(of_chat.commands.iter(), id)).collect();
        let mut back: Vec<_> = back.iter().filter_map(|id| of_chat.commands.get_mut(id)?.said.take()).collect();
        back.sort_by_key(|said| said.pressed);
        if is_all {
            left.remove(chat);
        } else {
            of_chat.failures = of_chat.failures.saturating_add(1);
            of_chat.retry_at_ms = Some(now_ms.saturating_add(backoff_ms(of_chat.failures)));
        }
        for id in &arrived {
            self.is_in_its_chat(id);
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
        for said in back {
            let place = OutgoingPlace::Here { prior_engine: None };
            let rec = OutgoingRecord { place, from_restart: false, is_unclear: false, ..said.into_record() };
            let id = rec.submission.message_id.clone();
            self.snapshot.commands.remove(&id);
            self.returned_queued.push(rec.key.clone());
            self.snapshot.outgoing.insert(id.clone(), rec);
            self.finish_outgoing_return_to_draft(&id);
        }
        self.keep_drafts();
    }
}
