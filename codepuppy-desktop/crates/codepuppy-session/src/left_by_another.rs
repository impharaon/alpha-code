//! What an engine may have in its queue still that is not to be carried out: what an account sent that is not here any
//! more, and what the user removed or took back while no engine ran. That queue is on the disk and outlives every
//! engine, and the next turn of a chat carries out what waits there, whoever is signed in and pays by then. So all of it
//! is taken out before anything else goes to its chat. What another account wrote is in that chat to be sent since the
//! account changed, and only the user sends it.
//!
//! An engine is told to let go of a name that the disk has, and of no other: what it says besides is written down first,
//! as what a command made or, where nobody here can say whose it is, as a message of that chat which the user has back.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, CanonicalDirectory, EngineGeneration, InboxItemId, MessageId, SessionId,
};
use codepuppy_contracts::ports::TimestampedIdMint;
use codepuppy_contracts::session::PromptSubmissionSnapshot;
use serde::{Deserialize, Serialize};

use crate::dock::InboxEvent;
use crate::on_its_way::Unclear;
use crate::outgoing::{
    OutgoingPlace, OutgoingRecord, OutgoingStep, OutgoingWish, OutgoingWorld, QueuedProbe, backoff_ms, may_call,
};
use crate::service::probe_submission;
use crate::unsent::UnsentTexts;
use crate::{
    CommandSent, ControlFailure, DomainError, Draft, DraftKey, EngineControl, EngineControlPort, PreparedPrompt,
    PromptReconcilePort, QueuedPrompt, ReconcileOutcome, SentCommand, SessionService, Snapshot, SubmissionRecord,
};

/// Whose a message is: who was signed in as it was pressed, and so who pays for it. Nothing that is learned later
/// changes that.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Whose {
    /// Of that account, or nobody was signed in.
    Of(Option<AccountId>),
    /// It is written in this run, which does not know yet who is signed in: it is of whoever that turns out to be.
    #[serde(rename(serialize = "not-known", deserialize = "now"))]
    Now,
    /// The run it was written in never got to know that, so it is of nobody who is here.
    #[default]
    NotKnown,
}

impl Whose {
    /// Whether it is of another one than `account`.
    fn is_of_another(&self, account: &Option<AccountId>) -> bool {
        match self {
            Self::Of(whose) => whose != account,
            Self::Now => false,
            Self::NotKnown => true,
        }
    }
}

/// What is left in one chat.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Left {
    /// What waits by its name, which is the engine's own for what a command made.
    pub(crate) messages: BTreeSet<MessageId>,
    /// Those of them that are requests to sum the chat up.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    summaries: BTreeSet<MessageId>,
    /// The commands of which nothing is to be carried out, by whatever name it waits.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) commands: BTreeSet<MessageId>,
    /// Another account sent whatever waits there, also what nobody here knows.
    #[serde(default)]
    is_of_another: bool,
    /// Something is to go there and a file cannot be read that may say of what waits there whose that is.
    #[serde(skip)]
    pub(crate) is_unread: bool,
    /// A name was found and the disk does not have it yet: an engine lets go of nothing that only this run knows of.
    #[serde(skip)]
    pub(crate) is_to_be_kept: bool,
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
        let Self { messages, summaries, commands, is_of_another, .. } = self.clone();
        Self { messages, summaries, commands, is_of_another, ..Self::default() }
    }

    pub(crate) fn goes_on_with(&mut self, earlier: Self) {
        self.messages.extend(earlier.messages);
        self.summaries.extend(earlier.summaries);
        self.commands.extend(earlier.commands);
        self.is_of_another |= earlier.is_of_another;
        self.is_unread |= earlier.is_unread;
        self.is_to_be_kept |= earlier.is_to_be_kept;
    }

    /// Whether the queue is to be looked through for what no name is known of.
    fn looks(&self) -> bool {
        self.is_of_another || self.is_unread || !self.commands.is_empty()
    }

    /// None starts for it: whatever is to go to `chat` has one start, and nothing carries it out before that. What is
    /// still being handed over ends first.
    pub(crate) fn step(
        &self,
        chat: &SessionId,
        records: &BTreeMap<MessageId, OutgoingRecord>,
        world: &OutgoingWorld<'_>,
    ) -> Option<OutgoingStep> {
        let is_free = self.asked.is_none() && !self.is_to_be_kept;
        let is_due = is_free && self.retry_at_ms.is_none_or(|due| due <= world.now_ms);
        let is_out =
            !records.values().any(|rec| rec.submission.session_id.as_ref() == Some(chat) && rec.is_being_sent());
        let engine = world.current_engine.filter(|_| is_due && is_out)?.generation;
        Some(OutgoingStep::TakeOut { chat: chat.clone(), engine })
    }

    /// Whether `id` is to be taken out there, or what it made is.
    pub(crate) fn has(&self, id: &MessageId) -> bool {
        self.messages.contains(id) || self.commands.contains(id)
    }

    /// Nobody can say yet whose what waits there is.
    pub(crate) const fn is_asked_whose(&mut self) {
        self.is_unread = true;
    }

    pub(crate) const fn begins(&mut self, engine: EngineGeneration) {
        self.asked = Some(engine);
    }

    pub(crate) const fn retries(&mut self) {
        self.retry_at_ms = None;
    }

    /// The one that was asked is no more: what it says of it still says nothing.
    const fn is_for_the_next_engine(&mut self) {
        (self.asked, self.failures, self.retry_at_ms) = (None, 0, None);
    }
}

/// What is to be [taken out](take_out) of the queue of a chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToTakeOut {
    pub messages: BTreeSet<MessageId>,
    /// Whatever else waits there is to be said.
    pub looks: bool,
}

/// What waits in the queue of a chat, as the engine has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaitsThere {
    Said(QueuedPrompt),
    /// A request to sum the chat up.
    Summary(InboxItemId),
}

impl WaitsThere {
    pub const fn item(&self) -> &InboxItemId {
        match self {
            Self::Said(QueuedPrompt { id, .. }) | Self::Summary(id) => id,
        }
    }
}

/// What became of what was to be [taken out](take_out). The default is that of an engine that did not say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TakenOut {
    /// The engine was at these messages before: they are in the chat.
    pub arrived: Vec<MessageId>,
    /// No engine has these.
    pub gone: Vec<MessageId>,
    /// What waits there besides, where that was asked. It waits there still.
    pub waits: Vec<WaitsThere>,
    /// The engine was asked what waits there besides.
    pub has_looked: bool,
    /// The engine answered for all it was asked for.
    pub is_all: bool,
}

/// Has the engine let go of what waits by its name in its queue for `chat` and is not to be carried out, and say what else
/// waits there. Of a message that is only not found nobody knows where it is: one is gone once the engine answered that it
/// lets go of it and has nothing of it then.
pub fn take_out(
    prompts: &dyn PromptReconcilePort,
    control: &dyn EngineControlPort,
    chat: &SessionId,
    ToTakeOut { messages, looks }: &ToTakeOut,
) -> TakenOut {
    let mut taken = TakenOut { has_looked: *looks, is_all: true, ..TakenOut::default() };
    for id in messages {
        let item = InboxItemId::new(id.as_str()).ok();
        let answer = item.map(|item| control.control(&EngineControl::CancelQueued { session: chat.clone(), item }));
        match prompts.probe_queued(chat, id) {
            QueuedProbe::Delivered => taken.arrived.push(id.clone()),
            QueuedProbe::Absent | QueuedProbe::NoChat if answer.is_none_or(lets_go) => taken.gone.push(id.clone()),
            _ => taken.is_all = false,
        }
    }
    let waits = if *looks { prompts.in_queue(chat) } else { Some(Vec::new()) };
    taken.is_all &= waits.is_some();
    taken.waits = waits.unwrap_or_default();
    taken.waits.retain(|waits| !messages.iter().any(|known| known.as_str() == waits.item().as_str()));
    taken
}

/// Whether an engine that was told to let go of something gave this `answer` to it: that it did, or that there is nothing.
pub(crate) const fn lets_go(answer: Result<(), ControlFailure>) -> bool {
    matches!(answer, Ok(()) | Err(ControlFailure::Refused))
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
    /// The command that left `made` in the queue, if that is known by now.
    fn command_that_made(&self, made: &MessageId) -> Option<MessageId> {
        self.commands.iter().find(|(_, of)| of.made.contains(made)).map(|(command, _)| command.clone())
    }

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
        left.map(|left| ToTakeOut { messages: left.messages.clone(), looks: left.looks() }).unwrap_or_default()
    }

    /// The user took the message `rec` back, or has it back as it was not handed over, and no engine is asked for it any
    /// more. The next one lets go of it first if one may have it, and of what it says again. What the engine named itself
    /// it is asked for then.
    pub(crate) fn is_left_in_the_queue(&mut self, rec: &OutgoingRecord) {
        let Some(chat) = rec.submission.session_id.clone() else { return };
        let own = rec.may_be_with_an_engine().then_some(&rec.submission);
        let sent = own.into_iter().chain(rec.unclear.iter().map(|sent| &sent.submission));
        sent.for_each(|sent| self.is_to_leave(&chat, &sent.message_id));
    }

    /// The engine lets go of `id` before anything goes to `chat`.
    fn is_to_leave(&mut self, chat: &SessionId, id: &MessageId) {
        if let (Some(timeline), Ok(id)) = (self.timelines.get_mut(chat), InboxItemId::new(id.as_str())) {
            timeline.dock_mut().apply(InboxEvent::Cancelled { id });
        }
        let left = self.engines.left.entry(chat.clone()).or_default();
        let names = if self.commands.contains_key(id) { &mut left.commands } else { &mut left.messages };
        names.insert(id.clone());
    }

    /// A message is sent that is made of `unclear`, which nobody knows the outcome of, and is another one than those. They
    /// are what the user wrote before, so what waits of them is taken out: what is in the chat by then stays there. A
    /// command is looked for as this one goes out.
    pub(crate) fn is_sent_instead_of(&mut self, unclear: &[Unclear]) {
        for sent in unclear.iter().map(|earlier| &earlier.submission) {
            let is_back = self.outgoing.get(&sent.message_id).is_none_or(OutgoingRecord::is_in_draft);
            if let Some(chat) = sent.session_id.as_ref().filter(|_| is_back && !may_call(sent)) {
                self.is_to_leave(chat, &sent.message_id);
            }
        }
    }

    /// Nothing waits in `chat` once it is at rest, so what the commands there said is asked for no more, but for those an
    /// engine is still to answer for.
    pub(crate) fn forgets_what_was_carried_out(&mut self, chat: &SessionId) {
        if self.timelines.get(chat).is_some_and(|timeline| !timeline.may_wait()) {
            let left = &self.engines.left;
            let is_open = |id: &MessageId| left.get(chat).is_some_and(|left| left.commands.contains(id));
            let over = self.commands.iter_mut().filter(|(id, of)| &of.chat == chat && !is_open(id));
            over.for_each(|(_, of)| of.is_over());
        }
    }

    /// Whose everything is that was pressed and may be with an engine.
    fn whose_mut(&mut self) -> impl Iterator<Item = &mut Whose> {
        let Self { outgoing, submissions, commands, unsent, .. } = self;
        let of_records = outgoing.values_mut().map(|rec| (&mut rec.whose, &mut rec.unclear));
        let sent = of_records.chain(submissions.values_mut().map(|sent| (&mut sent.whose, &mut sent.unclear)));
        let sent = sent.flat_map(|(own, unclear)| [own].into_iter().chain(unclear.iter_mut().map(|of| &mut of.whose)));
        let said = commands.values_mut().filter_map(|of| of.said.as_mut()).map(|said| &mut said.whose);
        sent.chain(said).chain(unsent.whose_mut())
    }

    /// Whether anything here says of the message `id` that it was sent, or what made it.
    fn is_known_here(&self, id: &MessageId) -> bool {
        let sent = self.outgoing.contains_key(id) || self.submissions.contains_key(id) || self.is_admitted(id);
        let said = self.outgoing.values().flat_map(|rec| &rec.unclear);
        let mut said = said.chain(self.submissions.values().flat_map(|sent| &sent.unclear));
        sent || self.is_in_a_draft(id)
            || said.any(|earlier| &earlier.submission.message_id == id)
            || self.command_that_made(id).is_some()
    }

    /// Whose the command `id` is, as far as that is known.
    fn whose_command(&self, id: &MessageId) -> Option<&Whose> {
        let said = self.commands.get(id).and_then(|of| of.said.as_ref()).map(|said| &said.whose);
        let sent = || self.outgoing.get(id).map(|rec| &rec.whose);
        said.or_else(sent).or_else(|| self.submissions.get(id).map(|sent| &sent.whose))
    }

    /// Everything an engine may have `of_another` one is left there: what it took, what nobody knows the outcome of, what a
    /// later message or a draft says of such a one, and what the commands made there by a name nobody here knows. When the
    /// account changes (`is_change`) so is what else can wait in a chat.
    fn leaves_what_an_engine_may_have(&mut self, of_another: &dyn Fn(&Whose) -> bool, is_change: bool) {
        let is_unknown = |sent: &&SubmissionRecord| sent.is_unknown();
        let may_be_there = |rec: &&OutgoingRecord| rec.may_be_with_an_engine() || rec.from_restart;
        let sent = self.outgoing.values().filter(may_be_there).map(|rec| (&rec.whose, &rec.submission));
        let sent = sent.chain(self.submissions.values().filter(is_unknown).map(|sent| (&sent.whose, &sent.submission)));
        let said = self.outgoing.values().flat_map(|rec| &rec.unclear);
        let said = said.chain(self.submissions.values().flat_map(|sent| &sent.unclear));
        let sent = sent.chain(said.map(|earlier| (&earlier.whose, &earlier.submission)));
        let sent = sent.chain(self.unsent.unknown_in_drafts());
        let is_over = |id: &MessageId| self.is_admitted(id) && !self.outgoing.contains_key(id);
        let sent = sent.filter(|(whose, sent)| of_another(whose) && !is_over(&sent.message_id));
        let messages = sent.filter(|(_, sent)| !self.commands.contains_key(&sent.message_id));
        let messages: Vec<_> =
            messages.filter_map(|(_, s)| Some((s.session_id.clone()?, s.message_id.clone()))).collect();
        let is_its = |id: &MessageId| self.whose_command(id).map_or(is_change, of_another);
        let is_unheard = |id: &MessageId| {
            self.outgoing.contains_key(id) || self.submissions.get(id).is_some_and(SubmissionRecord::is_unknown)
        };
        let commands = self.commands.iter().filter(|(id, of)| of.may_run && is_its(id));
        let commands: Vec<_> =
            commands.map(|(id, of)| (of.chat.clone(), id.clone(), of.said.is_some() || is_unheard(id))).collect();
        let summaries = self.unsent.summaries.iter().filter(|(_, whose)| of_another(whose)).map(|(chat, _)| chat);
        let at_work = self.timelines.iter().filter(|(_, timeline)| is_change && timeline.may_wait());
        let asked = commands.iter().filter(|(.., is_open)| *is_open).map(|(chat, ..)| chat);
        let chats =
            summaries.chain(at_work.map(|(chat, _)| chat)).chain(asked).chain(messages.iter().map(|(chat, _)| chat));
        let chats: BTreeSet<_> = chats.cloned().collect();
        // Whatever was asked for it is an engine of the account before.
        for left in self.engines.left.values_mut() {
            *left = Left { is_to_be_kept: left.is_to_be_kept, ..left.unasked() };
        }
        for chat in &chats {
            self.engines.left.entry(chat.clone()).or_default();
        }
        for (_, left) in self.engines.left.iter_mut().filter(|(chat, _)| is_change || chats.contains(*chat)) {
            left.is_of_another = true;
        }
        for (chat, id) in messages {
            self.engines.left.entry(chat).or_default().messages.insert(id);
        }
        for (chat, id, _) in commands {
            self.engines.left.get_mut(&chat).into_iter().for_each(|left| _ = left.commands.insert(id.clone()));
        }
        self.unsent.summaries.retain(|_, whose| !of_another(whose));
    }
}

/// Who is signed in, or that it is nobody, and since which epoch: every sign-in begins one, and so does its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedIn {
    pub epoch: AccountEpoch,
    pub account: Option<AccountId>,
}

/// What this run knows of who is signed in, and so of whose the messages of an earlier one are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum AccountSeen {
    #[default]
    NotYet,
    /// The sign-in is there and could not be read.
    Unread,
    /// Who that is, or that it is nobody.
    Known(SignedIn),
}

impl OutgoingRecord {
    /// Whether an engine has or had it, as far as anybody knows. What an earlier run handed over may have arrived.
    pub(crate) fn may_be_with_an_engine(&self) -> bool {
        let is_or_was_there = match self.place {
            OutgoingPlace::Here { prior_engine } => prior_engine.is_some(),
            _ => self.from_restart || !self.is_with_none(),
        };
        is_or_was_there || self.is_unclear
    }

    /// Whether the user took it back and an engine may have it still: until one answered for it a turn of its chat would
    /// carry it out.
    pub(crate) fn is_being_taken_back(&self) -> bool {
        matches!(self.wish, OutgoingWish::Drop | OutgoingWish::BackToDraft) && self.may_be_with_an_engine()
    }
}

impl SessionService {
    /// Whose what is pressed now is.
    pub(crate) fn whose_is_pressed_now(&self) -> Whose {
        match &self.account_seen {
            AccountSeen::Known(here) => Whose::Of(here.account.clone()),
            AccountSeen::NotYet | AccountSeen::Unread => Whose::Now,
        }
    }

    /// `here` is signed in, or nobody is. Whoever finds that out first tells it, and what is told once more is no news.
    /// Nothing another one sent goes on for them. What waits for the same one goes on waiting, and is theirs to go on with
    /// if the sign-in it was sent under is over: that took its engine along. The first one a run knows of is no other one
    /// for having been read: what was written in this run already goes on for them by itself.
    pub(crate) fn account_is(&mut self, here: SignedIn) {
        let before = match &self.account_seen {
            AccountSeen::Known(seen) if seen.epoch >= here.epoch => return,
            AccountSeen::Known(seen) => Some(seen.account.clone()),
            AccountSeen::NotYet | AccountSeen::Unread => None,
        };
        let account = here.account.clone();
        self.first_sign_in.get_or_insert(here.epoch);
        self.account_seen = AccountSeen::Known(here);
        let is_new = |whose: &&mut Whose| **whose == Whose::Now;
        let whose = before.as_ref().unwrap_or(&account);
        self.snapshot.whose_mut().filter(is_new).for_each(|now| *now = Whose::Of(whose.clone()));
        if before.as_ref() == Some(&account) {
            self.snapshot.engines.left.values_mut().for_each(Left::is_for_the_next_engine);
            return self.nothing_goes_on_without_its_engine(None);
        }
        self.nothing_was_sent_for_this_account(&|whose| whose.is_of_another(&account), before.is_some());
        self.snapshot.outgoing.values_mut().for_each(|rec| rec.is_of_unread = false);
        if before.is_some() {
            self.nothing_goes_on_by_itself(&BTreeSet::new());
        }
    }

    /// Somebody may be signed in, and nobody can read who. What an earlier run sent goes on waiting for whoever it is, and
    /// what is written in this run goes its way.
    pub(crate) fn account_unread(&mut self) {
        if matches!(self.account_seen, AccountSeen::Known(_)) {
            return;
        }
        self.account_seen = AccountSeen::Unread;
        for rec in self.snapshot.outgoing.values_mut().filter(|rec| rec.from_restart) {
            rec.is_of_unread = true;
        }
    }

    /// What an earlier run kept, as it is for the account that is known by now. A comment that is being written is of no
    /// message, so it is there whoever is signed in, and so is its chat when no engine has named that.
    pub(crate) fn for_this_account(&mut self, mut texts: UnsentTexts) -> UnsentTexts {
        let AccountSeen::Known(here) = self.account_seen.clone() else { return texts };
        let (writing, unproven) = (std::mem::take(&mut texts.writing), texts.unproven.clone());
        let mut earlier = Self::default();
        earlier.snapshot.unsent.given_back.clone_from(&self.snapshot.unsent.given_back);
        earlier.unsent_read(texts);
        earlier.account_is(here);
        earlier.snapshot.sync_outgoing_to_unsent();
        self.returned_queued.append(&mut earlier.returned_queued);
        (earlier.snapshot.unsent.writing, earlier.snapshot.unsent.unproven) = (writing, unproven);
        earlier.snapshot.unsent
    }

    /// What was not begun of what is `of_another` one is in its draft again, whole, and what an engine may have of it is
    /// [left there](Snapshot::leaves_what_an_engine_may_have).
    fn nothing_was_sent_for_this_account(&mut self, of_another: &dyn Fn(&Whose) -> bool, is_change: bool) {
        self.snapshot.leaves_what_an_engine_may_have(of_another, is_change);
        let ids: Vec<MessageId> = self.snapshot.outgoing.keys().cloned().collect();
        for id in ids {
            // What is being handed over ends with its own answer.
            let is_over =
                |rec: &&OutgoingRecord| !matches!(rec.place, OutgoingPlace::Going { .. }) || !rec.is_being_sent();
            let rec = self.snapshot.outgoing.get(&id).filter(is_over).filter(|rec| of_another(&rec.whose));
            let Some(rec) = rec else { continue };
            if rec.wish == OutgoingWish::Drop {
                self.finish_outgoing_drop(&id);
                continue;
            }
            let is_news = rec.wish != OutgoingWish::BackToDraft && (rec.from_restart || !rec.is_in_draft());
            self.returned_queued.extend(is_news.then(|| rec.key.clone()));
            self.finish_outgoing_return_to_draft(&id);
        }
    }

    /// Whether all there is of what earlier runs kept was read by now. While something of it was not, nobody can say
    /// whose it is what an engine has in its queue: so that is asked what waits in a chat before the first turn there.
    pub(crate) fn unsent_looked(&mut self, is_all: bool) {
        let engines = &mut self.snapshot.engines;
        if is_all {
            engines.unread = None;
            self.snapshot.unsent.given_back.clear();
            engines.left.values_mut().for_each(|left| left.is_unread = false);
            engines.left.retain(|_, left| left.looks() || !left.messages.is_empty());
        } else {
            engines.unread.get_or_insert_default();
            let goes = self.snapshot.outgoing.values().filter(|rec| rec.goes_out());
            let chats: BTreeSet<_> = goes.filter_map(|rec| rec.submission.session_id.clone()).collect();
            chats.iter().for_each(|chat| self.snapshot.engines.is_asked_whose(chat));
        }
    }

    /// The disk has `texts` now, if anybody knows what it has. What an engine is to let go of is written there by its name.
    pub fn unsent_is_kept(&mut self, texts: Option<&UnsentTexts>) {
        for (chat, left) in &mut self.snapshot.engines.left {
            let kept = texts.and_then(|texts| texts.left_in(chat));
            left.is_to_be_kept &= !kept.is_some_and(|kept| left.messages.is_subset(&kept.messages));
        }
        self.snapshot.outgoing.values_mut().for_each(|rec| rec.is_unwritten = false);
        self.wake_outgoing_backoff();
    }

    /// Applies what was found of `id`. One that is left and in its chat by now is none to be taken out. While it waits in
    /// the queue only [what is taken out](Self::settle_taken_out) decides, without another press, and an engine that
    /// answers is asked for that now.
    pub fn settle_look_up(&mut self, id: &MessageId, found: LookedUp) -> Result<ReconcileOutcome, DomainError> {
        let place = match found {
            LookedUp::Sent(outcome) => return self.settle_reconcile_probe(id, outcome),
            LookedUp::Left(place) => place,
        };
        let of_id = self.snapshot.engines.left.values_mut().filter(|left| left.has(id));
        match place {
            QueuedProbe::Delivered => {
                of_id.for_each(|left| _ = left.messages.remove(id));
                self.is_in_its_chat(id);
                return Ok(ReconcileOutcome::Accepted);
            }
            QueuedProbe::StillQueued | QueuedProbe::Absent | QueuedProbe::NoChat => of_id.for_each(Left::retries),
            QueuedProbe::StillUnknown => {}
        }
        Ok(ReconcileOutcome::StillUnknown)
    }

    /// The engine was at `id`.
    fn is_in_its_chat(&mut self, id: &MessageId) {
        self.settle_seen(id);
        self.settle_outgoing_delivered(id);
    }

    /// The engine of `engine` was asked for what is left in `chat` and `taken` is what became of it. What it named itself is
    /// written down first, by its command, and taken out then: nothing leaves a queue that only this run knows of.
    pub(crate) fn settle_taken_out(
        &mut self,
        chat: &SessionId,
        engine: EngineGeneration,
        taken: TakenOut,
        now_ms: u64,
    ) {
        let Some(of_chat) = self.snapshot.engines.left.get_mut(chat).filter(|left| left.asked == Some(engine)) else {
            return;
        };
        of_chat.asked = None;
        let TakenOut { arrived, gone, waits, has_looked, is_all } = taken;
        of_chat.messages.retain(|id| !arrived.contains(id) && !gone.contains(id));
        for id in arrived.iter().chain(&gone).filter(|id| of_chat.summaries.remove(*id)) {
            self.dropped_summaries.extend(gone.contains(id).then(|| chat.clone()));
        }
        for id in &arrived {
            match self.snapshot.command_that_made(id) {
                Some(command) => self.snapshot.commands.get_mut(&command).into_iter().for_each(CommandSent::is_over),
                None => self.is_in_its_chat(id),
            }
        }
        // In the order they were pressed in.
        let mut nowhere: Vec<_> =
            gone.iter().map(|id| self.snapshot.command_that_made(id).unwrap_or_else(|| id.clone())).collect();
        nowhere.sort_by_key(|id| self.snapshot.press_of(id));
        nowhere.dedup();
        nowhere.iter().for_each(|id| self.is_nowhere(id));
        self.snapshot.unsent.are_known_to_be_nowhere(&gone);
        let found: Vec<_> = waits.into_iter().map(|waits| self.is_found_there(chat, waits)).collect();
        let is_all = is_all && found.iter().all(Option::is_some);
        self.has_answered_for(chat, is_all, has_looked, found.contains(&Some(true)), now_ms);
        self.keep_drafts();
    }

    /// An engine said of the queue of `chat` what is there: `is_all` if it answered for all it was asked for, and
    /// `has_found` if that is more than was known. It says nothing of what was added since it was asked.
    fn has_answered_for(&mut self, chat: &SessionId, is_all: bool, has_looked: bool, has_found: bool, now_ms: u64) {
        let Snapshot { engines, commands, .. } = &mut self.snapshot;
        let Some(of_chat) = engines.left.get_mut(chat) else { return };
        if has_found {
            (of_chat.is_to_be_kept, of_chat.failures) = (true, 0);
        } else if is_all && (!of_chat.messages.is_empty() || of_chat.looks() && !has_looked) {
            of_chat.retries();
        } else if is_all {
            // Nothing of them waits there: they were carried out, or are in a draft.
            let left = engines.left.remove(chat).unwrap_or_default();
            engines.unread.iter_mut().for_each(|looked| _ = looked.insert(chat.clone()));
            left.commands.iter().for_each(|id| commands.get_mut(id).into_iter().for_each(CommandSent::is_over));
        } else {
            of_chat.failures = of_chat.failures.saturating_add(1);
            of_chat.retry_at_ms = Some(now_ms.saturating_add(backoff_ms(of_chat.failures)));
        }
    }

    /// An engine let go of `id` and has nothing of it: it is a draft like any other, if the user did not remove it.
    fn is_nowhere(&mut self, id: &MessageId) {
        if let Some(said) = self.snapshot.commands.get_mut(id).and_then(|of| of.said.take()) {
            let place = OutgoingPlace::Here { prior_engine: None };
            let rec = OutgoingRecord { place, from_restart: false, is_unclear: false, ..said.into_record() };
            self.snapshot.commands.remove(id);
            self.returned_queued.push(rec.key.clone());
            self.snapshot.outgoing.insert(id.clone(), rec);
            return self.finish_outgoing_return_to_draft(id);
        }
        if let Some(rec) = self.snapshot.outgoing.get_mut(id).filter(|rec| !rec.is_in_draft()) {
            if !rec.is_being_taken_back() {
                // It was sent again since: it goes out now, or is asked for as before.
                return;
            }
            (rec.place, rec.from_restart, rec.is_unclear) = (OutgoingPlace::Here { prior_engine: None }, false, false);
            return match rec.wish {
                OutgoingWish::Drop => self.finish_outgoing_drop(id),
                _ => self.finish_outgoing_return_to_draft(id),
            };
        }
        self.snapshot.outgoing.remove(id);
        self.snapshot.submissions.remove(id);
        self.snapshot.commands.remove(id);
        self.snapshot.unsent.are_known_to_be_nowhere(std::slice::from_ref(id));
        self.release_unused_latest(id);
    }

    /// `waits` is in the queue of `chat` and was not known to be. Whether it is to be taken out as well: what a command made
    /// goes with that, and what nobody here can claim is a message of its chat again before it does. `None` while there is
    /// no composer for that.
    fn is_found_there(&mut self, chat: &SessionId, waits: WaitsThere) -> Option<bool> {
        let id = MessageId::new(waits.item().as_str()).ok()?;
        let left = self.snapshot.engines.left.get(chat)?;
        let (is_of_another, is_unread, is_known) =
            (left.is_of_another, left.is_unread, self.snapshot.is_known_here(&id));
        let of_chat = self.snapshot.commands.iter().filter(|(_, of)| &of.chat == chat && of.may_run);
        let made_by = if is_known { None } else { left_by(of_chat, &id) };
        let (is_to_go, is_summary) = match (waits, &made_by) {
            (WaitsThere::Summary(_), _) => {
                (is_of_another || is_unread && !self.snapshot.unsent.summaries.contains_key(chat), true)
            }
            (WaitsThere::Said(_), Some(command)) => (left.commands.contains(command), false),
            (WaitsThere::Said(_), None) if is_known => (false, false),
            // Whoever could say whose it is could not be read.
            (WaitsThere::Said(queued), None) if is_unread || TimestampedIdMint::is_formed_here(id.as_str()) => {
                self.is_unclaimed(chat, &id, queued)?;
                (true, false)
            }
            (WaitsThere::Said(_), None) => (is_of_another, false),
        };
        let Snapshot { engines, commands, .. } = &mut self.snapshot;
        let Some(left) = engines.left.get_mut(chat).filter(|_| is_to_go) else { return Some(false) };
        left.messages.insert(id.clone());
        if is_summary {
            left.summaries.insert(id);
        } else if let Some(command) = made_by.and_then(|command| commands.get_mut(&command)) {
            command.made.insert(id);
        }
        Some(true)
    }

    /// Nobody here knows whose `queued` is, which waits in `chat` as `id`: it is a message of that chat which is taken back,
    /// as the engine has it.
    fn is_unclaimed(&mut self, chat: &SessionId, id: &MessageId, queued: QueuedPrompt) -> Option<()> {
        let (key, directory) = self.place_in(chat)?;
        let engine = self.snapshot.engines.last().unwrap_or_else(|| EngineGeneration::new(1));
        let of = self.as_the_engine_has_it(&key, id, queued, directory);
        let (place, wish) = (OutgoingPlace::There { engine }, OutgoingWish::BackToDraft);
        let mut rec = OutgoingRecord { place, wish, whose: Whose::NotKnown, model_decided: true, ..of };
        rec.submission.session_id = Some(chat.clone());
        self.is_given_back(chat, &mut rec);
        self.snapshot.outgoing.insert(id.clone(), rec);
        Some(())
    }

    /// Of `rec`, which waits in `chat`, there is only what the engine says, since what was kept of it here could not be read.
    /// Once that is, it brings the message no second time, but the files of it where the engine named none.
    pub(crate) fn is_given_back(&mut self, chat: &SessionId, rec: &mut OutgoingRecord) {
        let id = rec.submission.message_id.clone();
        if rec.confirmed.attachments.is_empty() && rec.confirmed.mentions.is_empty() {
            rec.confirmed.awaits_files_of.insert(id.clone());
        }
        self.snapshot.unsent.given_back.insert(id, chat.clone());
    }

    /// Those in `texts` that nobody here could claim before, as they were sent.
    pub(crate) fn given_back_of(&self, texts: &UnsentTexts) -> Vec<Unclear> {
        let given_back = &self.snapshot.unsent.given_back;
        texts.sent().filter(|sent| given_back.contains_key(&sent.submission.message_id)).collect()
    }

    /// What nobody here could claim is known by now as it was `sent`, with its files and all else the engine does not say:
    /// the user has that instead. Where they changed it since, that stays as it is and only the files come along. One they
    /// sent again or took away stays that way.
    pub(crate) fn is_as_it_was_sent(&mut self, sent: Unclear) {
        let Unclear { pressed, submission, draft: confirmed, comments, .. } = sent;
        let id = submission.message_id.clone();
        let numbers = comments.taken().iter().map(|comment| comment.id.0);
        self.comments_written = numbers.fold(self.comments_written, u64::max);
        let place = self.snapshot.unsent.untouched(&id).cloned();
        let awaits = |draft: &Draft| draft.awaits_files_of.contains(&id);
        let is_a_draft = place.is_some()
            || self.snapshot.drafts.values().any(awaits)
            || self.snapshot.unsent.drafts_await_files_of(&id);
        let Snapshot { outgoing, submissions, .. } = &mut self.snapshot;
        let rec = outgoing.get_mut(&id);
        let is_back = rec.as_ref().is_none_or(|rec| rec.is_in_draft());
        // An engine may have it still, and what is known of that stays as it is. So do the comments of it where the draft was
        // changed: that has them as the engine said them.
        if let Some(rec) = rec.filter(|rec| if is_back { is_a_draft } else { rec.is_being_taken_back() }) {
            (rec.submission, rec.confirmed, rec.disk_dirty) = (submission.clone(), confirmed.clone(), true);
            if place.is_some() || !is_back {
                rec.comments = comments.clone();
            }
        }
        if let Some(known) = submissions.get_mut(&id).filter(|_| is_back && is_a_draft) {
            (known.submission, known.confirmed) = (submission.clone(), confirmed.clone());
            if place.is_some() {
                known.comments = comments.clone();
            }
        }
        let is_untouched = |draft: &Draft| place.is_some() && draft.made_of.as_ref() == Some(&id);
        let composers = self.snapshot.drafts.iter().filter(|(_, draft)| is_untouched(draft) || awaits(draft));
        let composers: Vec<_> = composers.map(|(key, draft)| (key.clone(), is_untouched(draft))).collect();
        for (key, is_untouched) in composers {
            if is_untouched {
                self.snapshot.drafts.remove(&key);
                self.snapshot.clear_comments(&key);
                self.back.remove(&key);
            } else if let Some(draft) = self.snapshot.drafts.get_mut(&key) {
                draft.files_come(&id, &confirmed);
            }
            let back = self.back_in(&key);
            self.snapshot.keep_unsent_with_back(&key, &back, &mut self.typed);
            self.release_attachments(&key);
        }
        self.snapshot.unsent.is_replaced(&id);
        self.snapshot.unsent.files_come(&submission, &confirmed);
        if let Some(key) = place {
            self.put_back(PreparedPrompt {
                key,
                pressed,
                whose: Whose::NotKnown,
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
            });
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// What nobody here could claim was made by a command that is known by now: what the user has back is what they wrote
    /// there, and not what that made of it. If they went on with it as it was, they have had it.
    pub(crate) fn finds_who_made_it(&mut self) {
        let Snapshot { commands, outgoing, unsent, .. } = &self.snapshot;
        let of_command = |(id, chat): (&MessageId, &SessionId)| {
            let is_said = |command: &MessageId, of: &CommandSent| of.said.is_some() || outgoing.contains_key(command);
            let said = commands.iter().filter(|(command, of)| &of.chat == chat && of.may_run && is_said(command, of));
            let is_named_there = !TimestampedIdMint::is_formed_here(id.as_str());
            Some((id.clone(), left_by(said, id).filter(|_| is_named_there)?))
        };
        let made: Vec<_> = unsent.given_back.iter().filter_map(of_command).collect();
        for (id, command) in made {
            let is_a_draft = self.snapshot.is_in_a_draft(&id);
            let Snapshot { outgoing, submissions, commands, engines, .. } = &mut self.snapshot;
            let Some(of) = commands.get_mut(&command) else { continue };
            match outgoing.get(&id) {
                // It is still to be taken out, and by its command then.
                Some(rec) if rec.is_being_taken_back() => {
                    of.made.insert(id.clone());
                    engines.left.entry(of.chat.clone()).or_default().commands.insert(command);
                    outgoing.remove(&id);
                    submissions.remove(&id);
                }
                Some(_) => {}
                None if is_a_draft => {
                    self.purge_draft_copies_by_id(&id, None, false);
                    self.snapshot.unsent.loses(&id);
                    self.is_nowhere(&command);
                }
                None => of.is_over(),
            }
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// The composer and the folder of whoever wrote in `chat` last.
    fn place_in(&self, chat: &SessionId) -> Option<(DraftKey, CanonicalDirectory)> {
        let of_chat = self.snapshot.outgoing.values().filter(|rec| rec.submission.session_id.as_ref() == Some(chat));
        let last = of_chat.max_by_key(|rec| rec.pressed);
        last.map(|rec| (rec.key.clone(), rec.submission.directory.clone())).or_else(|| {
            let key = self.typed.last_typed(|of| of.session.as_ref() == Some(chat))?;
            Some((key.clone(), self.snapshot.chats.get(chat)?.directory.clone()))
        })
    }
}
