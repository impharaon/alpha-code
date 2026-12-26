//! The way of a prompt from its draft to the engine and back (ADR-059, design §4.9 RT-04).
//!
//! A press is one send. The prompt is prepared as it is pressed, which leaves the composer to the next one, and what
//! it still lacks is asked for without waiting: which models there are, the history of its chat, an engine. Until
//! then it waits: the window says so, and it can be taken back. Once an engine runs the prompt goes the way every
//! prompt goes. One that cannot go out was never sent: the window says why, and its text is in the draft again,
//! before what was typed since.
//!
//! What was sent is settled by its message id, under the account it was sent for, whichever engine runs by
//! then. A prompt nobody heard of is looked for and never sent again by itself. Sent again by the user it is the
//! same message to the engine; a command, which is none, is looked for first.

use std::sync::mpsc::{self, Receiver, Sender};

use codepuppy_contracts::models::{PreflightBlockReason, SendBlockReason};
use codepuppy_contracts::session::{CommentedLine, PromptPartSnapshotV1, PromptSubmissionSnapshot};
use codepuppy_models::{ChatChoice, SessionBinding};
use codepuppy_session::{
    HeldBack, PreparedPrompt, QueuedMoveEvent, QueuedMoveStep, QueuedProbe, SentCommand, StartedChat,
};

use super::*;
use crate::application::begin::NotNow;
use crate::application::engine_events::EngineEffect;
use crate::application::models::DISCOVERY;
use crate::application::receipts::nothing;
use crate::composition::engine::{CONVERSATION_SEND, EngineAnswer, EnginePoll, StartingEngine};
use crate::composition::managed_engine::{MissingEngine, chats_were_not_copied, predecessor_may_run};
use crate::runtime::AcquireError;

/// A message that waits. It goes out as it was when send was pressed, whatever the window shows by then.
pub(super) struct WaitingSend {
    window: WindowId,
    /// Whose message it is: it goes out for nobody else.
    epoch: AccountEpoch,
    pub(super) prepared: PreparedPrompt,
    /// What its chat brought to the choice of the model.
    asked: ChatChoice,
    /// Whether it has the model it goes out on, by what was known of the models then.
    is_decided: bool,
    /// The start of the engine it waits for. Without one it waits for something else to be known.
    starting: Option<StartingEngine>,
    /// An engine answered it already, so another one would know no better which models there are.
    is_answered: bool,
    /// It waits for the end of a command.
    follows: bool,
}

impl WaitingSend {
    pub(super) fn relocating(epoch: AccountEpoch, prepared: PreparedPrompt) -> Self {
        let submission = prepared.submission();
        let asked = ChatChoice {
            session: Some(submission.model.clone().map_or(SessionBinding::Unknown, SessionBinding::Model)),
            variant: submission.variant.clone(),
            ..ChatChoice::default()
        };
        Self {
            window: prepared.key().window,
            epoch,
            prepared,
            asked,
            is_decided: true,
            starting: None,
            is_answered: false,
            follows: false,
        }
    }

    pub(super) const fn key(&self) -> &DraftKey {
        self.prepared.key()
    }

    pub(super) const fn waits_for_engine(&self) -> bool {
        self.starting.is_some()
    }

    pub(super) const fn waits_for_command(&self) -> bool {
        self.follows
    }
}

/// Whether the message `submission` may be a command: the engine says what it is once it is asked.
fn may_call(submission: &PromptSubmissionSnapshot) -> bool {
    codepuppy_session::slash_call(&submission.text).is_some()
}

/// What `submission` says: its text, or without any the comments that went along.
fn said(submission: &PromptSubmissionSnapshot) -> &str {
    if !submission.text.trim().is_empty() {
        return &submission.text;
    }
    let text = submission.parts.iter().rev().find_map(|part| match part {
        PromptPartSnapshotV1::Text { text } => Some(text.as_str()),
        _ => None,
    });
    text.unwrap_or_default()
}

/// Whether an engine started now could offer what stops a send. One that runs may have started before the
/// user gave a key or added an endpoint, and without any it is not known which models there are.
const fn an_engine_may_help(reason: SendBlockReason) -> bool {
    matches!(
        reason,
        SendBlockReason::Preflight(PreflightBlockReason::NotReady | PreflightBlockReason::ByokNotRegistered)
            | SendBlockReason::NoModel
    )
}

impl Own<'_, ConversationScope> {
    /// Settles the prompt `message_id` by what its send came back with. The answer counts for the
    /// account it was sent under, whichever engine generation runs now. After an account change only
    /// a definite refusal is taken as it is; anything else leaves the outcome open for the read-only
    /// check, and nothing is sent again.
    fn prompt_ended(
        &mut self,
        window: Option<WindowId>,
        message_id: &MessageId,
        receipt: PromptReceipt,
        standing: Standing,
        effects: &mut Effects,
    ) {
        let sent_in = self.session.snapshot().submissions.get(message_id).map(|record| record.key.clone());
        let called = self.session.snapshot().submissions.get(message_id).filter(|record| may_call(&record.submission));
        let called = called.and_then(|record| record.submission.session_id.clone());
        if self.session.settle_stopped(message_id, &receipt) {
            called.into_iter().for_each(|session| effects.raise(EngineEffect::CallStopped(session)));
            return;
        }
        if let Some(why) = receipt.held_back {
            self.session.prompt_not_sent(message_id);
            if let Some(key) = sent_in {
                match why {
                    HeldBack::CommandUnread => {
                        self.say_unsent(key, Some(Unsent::Stopped(SendNotice::CommandUnread)));
                    }
                    HeldBack::File(file) => {
                        effects.raise(ConversationEffect::Refused { key, error: HostError::FileRefused(file) });
                    }
                }
            }
            return;
        }
        let taken = standing.is_current() || receipt.definitely_refused();
        let command = receipt.command.clone();
        let receipt = if taken { receipt } else { PromptReceipt { command, ..PromptReceipt::unanswered() } };
        // A submission the session domain no longer holds went with a data clear.
        let Ok(outcome) = self.session.settle_prompt_submission(message_id, receipt) else { return };
        if let (Some(session), SubmitOutcome::Rejected { .. } | SubmitOutcome::Unconfirmed { .. }) = (called, &outcome)
        {
            // What it asked may be over, and the message it made may be there.
            effects.raise(EngineEffect::ReadAgain(session));
        }
        match outcome {
            SubmitOutcome::Admitted { .. } => effects.look_again(ConversationEffect::Admitted),
            SubmitOutcome::Rejected { error, .. } => {
                // The draft it left from has been replaced, so no page still holds this refusal.
                if let Some(key) = sent_in
                    && !self.session.snapshot().submissions.contains_key(message_id)
                {
                    effects.raise(ConversationEffect::Refused { key, error: HostError::PromptRefused(error) });
                }
            }
            SubmitOutcome::Unconfirmed { .. } => {
                if let Some(window) = window
                    && !self.is_open(window)
                {
                    effects.look_again(ConversationEffect::GiveUp(window));
                }
            }
        }
    }
}

/// The send of the prompt `message_id` from `window`, for `lane`. One whose worker ended may have
/// reached the engine: the composer offers the read-only check.
fn send_job(
    lane: LaneName,
    window: Option<WindowId>,
    message_id: MessageId,
    send: impl FnOnce() -> PromptReceipt + Send + 'static,
) -> Job<ConversationScope> {
    let sent = message_id.clone();
    let send = move || -> Settle<ConversationScope> {
        let receipt = send();
        Box::new(move |own, standing, effects| {
            own.prompt_ended(window, &sent, receipt, standing, effects);
            None
        })
    };
    let send = Job::on(lane, send).asked_in(window).within(&[Scope::Account]).lost_untold();
    let unsent = message_id.clone();
    let send = send.if_lost(move |own, standing, effects| {
        own.prompt_ended(window, &message_id, PromptReceipt::unanswered(), standing, effects);
    });
    send.if_not_begun(move |own, _, _| own.session.prompt_not_sent(&unsent))
}

impl HostCore {
    /// A window whose new chat became a session shows that session from now on, so its timeline, stop and
    /// follow-ups address it. What the slot had is the session's already. A window that went to another
    /// chat meanwhile stays there.
    pub(super) fn follow_started_chats(&mut self) {
        for started in self.conversation.session.take_started_chats() {
            self.kernel.redraw();
            self.conversation.waiting.iter_mut().for_each(|send| send.prepared.follow(&started));
            let StartedChat { slot, session } = started;
            self.chat_is_in(slot.window, &session);
            self.own::<ConversationScope>().chat_became(slot.clone(), session.clone());
            if self.draft_key(slot.window).as_ref() == Some(&slot) {
                self.chat_becomes(slot.window, Some(session));
            }
        }
    }

    /// `window` begins another new chat in `workspace`. One it started there before that has no answer yet,
    /// or waits for the engine to start, leaves the slot to it.
    pub(in crate::application) fn leave_started_chat(&mut self, window: WindowId, workspace: WorkspaceId) {
        let slot = DraftKey { window, workspace, session: None };
        let ConversationScope { session, waiting, .. } = &mut self.conversation;
        // They go on waiting as the prompts of the session they start.
        let waiting = waiting.iter_mut().filter(|send| send.key() == &slot);
        let unsent = waiting.filter_map(|send| session.leave_unsent_chat(&mut send.prepared)).last();
        if let Some(session) = self.conversation.session.leave_unanswered_chat(&slot).or(unsent) {
            self.chat_is_in(window, &session);
            self.own::<ConversationScope>().chat_became(slot, session);
        }
    }

    /// The window of the chat `key` says why a message of it was refused: at once while it is in that chat, and
    /// otherwise when it is back there.
    pub(in crate::application) fn tell_of_send(&mut self, key: DraftKey, error: HostError) {
        if self.draft_key(key.window).as_ref() == Some(&key) {
            self.windows.tell(key.window, error);
        } else if let Some(session) = &key.session
            && let Some(window) =
                self.windows.ids().into_iter().find(|window| self.chat_session(*window).as_ref() == Some(session))
        {
            self.windows.tell(window, error);
        } else {
            self.own::<ConversationScope>().say_unsent(key, Some(Unsent::Refused(error)));
        }
    }

    /// The new chat of `window` goes on in the folder of `workspace`, unless its message is on its way or waits.
    pub(in crate::application) fn move_new_chat(&mut self, window: WindowId, workspace: &WorkspaceId) {
        let from = self.draft_key(window).filter(|from| from.session.is_none() && &from.workspace != workspace);
        if let Some(from) = from {
            let to = DraftKey { workspace: workspace.clone(), ..from.clone() };
            // Moving a draft cannot fail.
            self.conversation.session.apply(codepuppy_session::Command::NewChatMoved { from, to }).ok();
        }
    }

    /// Sends the draft of `key` as it is now, on the model its chat is on by `settings`. A press is a send: while
    /// it is not known which model that is, or no engine runs, the message waits and goes out by itself, or
    /// comes back with its reason. The engine is called on the prompt lane, once.
    pub(in crate::application) fn submit_prompt(
        &mut self,
        window: WindowId,
        key: DraftKey,
        directory: CanonicalDirectory,
        delivery: PromptDelivery,
        settings: &SettingsSnapshot,
    ) -> Result<(), HostError> {
        self.draft_passes(&key)?;
        // What waits goes first.
        self.follow_waiting_sends();
        let asked = self.chat_choice(&key, settings);
        let (model, variant, is_decided) = match self.checked(&key, &asked, &self.draft_words(&key)) {
            Some(SendCheck::Nothing) => return Ok(()),
            Some(SendCheck::Ready { model, variant }) => (model, variant, true),
            Some(SendCheck::Blocked(reason)) if !(an_engine_may_help(reason) && self.server.engine().is_some()) => {
                let why = Unsent::Stopped(SendNotice::Blocked(reason));
                self.own::<ConversationScope>().say_unsent(key, Some(why));
                return Ok(());
            }
            None | Some(SendCheck::Blocked(_)) => {
                (asked.explicit.as_ref().map(ModelKey::engine_ref), asked.variant.clone(), false)
            }
        };
        self.conversation.unsent_read(&key);
        let outdated = self.outdated_lines(&key);
        let session = &mut self.conversation.session;
        session.apply(codepuppy_session::Command::SetDraftModel { key: key.clone(), model, variant })?;
        let origin = PromptOrigin::for_followup(delivery);
        let is_outdated = |line: &CommentedLine| outdated.contains(line);
        let ids = self.kernel.ids.as_ref();
        let prepared = session.prepare_with_comments(&key, directory, origin, ids, &is_outdated)?;
        let epoch = self.account.epoch();
        let (starting, is_answered, follows) = (None, false, false);
        let send = WaitingSend { window, epoch, prepared, asked, is_decided, starting, is_answered, follows };
        self.go_on_with(send, None)
    }

    /// Whether the message `text` of the chat `key`, which brought `asked` to the choice of its model, can go out
    /// by what is known now. `None` while that is still being found out.
    fn checked(&self, key: &DraftKey, asked: &ChatChoice, text: &str) -> Option<SendCheck> {
        let begins = self.may_begin();
        if begins.is_err() || !self.models.is_known() {
            // A clear passes. Once the application ends nothing goes out, and what was written stays where it is.
            let is_nothing = begins == Err(NotNow::Ending) || text.trim().is_empty();
            return is_nothing.then_some(SendCheck::Nothing);
        }
        let mut asked = asked.clone();
        if let (None, Some(SessionBinding::Unknown), Some(session)) = (&asked.explicit, &asked.session, &key.session) {
            if let Some((model, variant)) = self.conversation.snapshot().bound_model(key) {
                asked.session = Some(SessionBinding::Model(model.clone()));
                asked.variant = variant.cloned();
            } else if self.server.is_history_due(session) {
                return None;
            }
        }
        let checked = models_binding::check_send(&self.models.resolved_for(&asked), text);
        let is_open = checked == SendCheck::Blocked(SendBlockReason::Preflight(PreflightBlockReason::NotReady))
            && !self.models.is_unknown()
            && self.is_reading_account_status();
        (!is_open).then_some(checked)
    }

    /// [`Self::checked`] for `send`. The model it was decided for stays as long as there is one: what a chat
    /// nobody picked a model in would go on with may be another one by now, and is asked for only without it.
    fn checked_send(&self, send: &WaitingSend) -> Option<SendCheck> {
        let submission = send.prepared.submission();
        if let Some(model) = submission.model.clone().filter(|_| send.is_decided) {
            let (session, variant) = (Some(SessionBinding::Model(model)), submission.variant.clone());
            let decided = ChatChoice { session, variant, ..ChatChoice::default() };
            let checked = self.checked(send.key(), &decided, said(submission));
            if !matches!(checked, Some(SendCheck::Blocked(_))) {
                return checked;
            }
        }
        self.checked(send.key(), &send.asked, said(submission))
    }

    /// Checks the last submission of `key` read-only, on the prompt lane. Never resends.
    pub(in crate::application) fn submit_reconcile(
        &mut self,
        window: WindowId,
        key: DraftKey,
    ) -> Result<(), HostError> {
        let Some(prompts) = self.server.prompts().cloned() else { return Ok(()) };
        let Some(record) = self.conversation.snapshot().latest_submission(&key) else { return Ok(()) };
        let (submission, command) = (record.submission.clone(), record.command.clone());
        let message_id = submission.message_id.clone();
        // A check whose worker ended first leaves the prompt as unconfirmed as before; it can be
        // checked again.
        let check = move || -> Settle<ConversationScope> {
            let outcome = codepuppy_session::probe_submission(prompts.as_ref(), &submission, command.as_ref());
            Box::new(move |own, standing, effects| {
                // What another account finds there says nothing about it.
                if standing.is_current()
                    && own.session.settle_reconcile_probe(&message_id, outcome) == Ok(ReconcileOutcome::Accepted)
                {
                    effects.look_again(ConversationEffect::Admitted);
                }
                None
            })
        };
        Ok(self.submit(Job::on(LaneName::Prompt, check).asked_in(window).within(&[Scope::Account]))?)
    }

    /// Looks for the commands nobody knows the outcome of whose chat has something new. One that is not found is as
    /// unknown as before: the user asks for the check that settles that.
    pub(in crate::application) fn look_for_lost(&mut self) {
        let Some(prompts) = self.server.prompts().cloned() else { return };
        for message_id in self.conversation.session.take_lost() {
            let Some(record) = self.conversation.snapshot().submissions.get(&message_id) else { continue };
            let (submission, command) = (record.submission.clone(), record.command.clone());
            let prompts = Arc::clone(&prompts);
            let look = move || -> Settle<ConversationScope> {
                let found = codepuppy_session::probe_submission(prompts.as_ref(), &submission, command.as_ref());
                Box::new(move |own, standing, effects| {
                    if standing.is_current()
                        && found == ReconcileOutcome::Accepted
                        && own.session.settle_reconcile_probe(&message_id, found).is_ok()
                    {
                        effects.look_again(ConversationEffect::Admitted);
                    }
                    None
                })
            };
            // The next news of the chat asks again.
            self.submit(Job::on(LaneName::Prompt, look).within(&[Scope::Account])).ok();
        }
    }

    /// Only the window a prompt was sent from can look for it. Once `window` closed, a prompt whose
    /// outcome is unknown keeps no engine any more.
    pub(in crate::application) fn give_up_unconfirmed(&self, window: WindowId) {
        let Some(engine) = self.server.engine() else { return };
        let of_window = self.conversation.snapshot().submissions.values().filter(|record| record.key.window == window);
        for record in
            of_window.filter(|record| matches!(record.state, codepuppy_session::SubmissionState::Unconfirmed { .. }))
        {
            if let Some(session) = &record.submission.session_id {
                engine.prompt_given_up(session, &record.submission.message_id);
            }
        }
    }

    /// The engine admitted a prompt. The first one of a new chat started its session, and the window it was
    /// sent from now shows it.
    pub(super) fn prompt_admitted(&mut self) {
        self.mark(StartupMilestone::FirstMessageAdmitted);
        self.follow_started_chats();
    }

    /// Goes on with `send` as far as it gets now; `heard` is what the engine it waits for answered. Until its
    /// model is known and an engine runs it waits, and returns at once. What was known before an engine ran is
    /// what the one before registered, so the engine that takes it is asked whether it has the model.
    fn go_on_with(&mut self, mut send: WaitingSend, heard: Option<EnginePoll>) -> Result<(), HostError> {
        let engine = self.server.engine().cloned();
        let mut hold = None;
        let mut held_generation = None;
        if heard.is_none() && self.has_to_follow(&mut send) {
            self.conversation.waiting.push(send);
            return Ok(());
        }
        match (heard, &engine) {
            (Some(EnginePoll::Starting), _) => {
                self.conversation.waiting.push(send);
                return Ok(());
            }
            (Some(EnginePoll::Ready(held)), Some(engine)) => {
                let generation = held.ports().generation;
                if engine.keeps_out_of_the_fence_of(generation) {
                    engine.give_back(held);
                    send.starting = None;
                } else {
                    held_generation = Some(generation);
                    hold = Some(EngineHold::new(Arc::clone(engine), held));
                    (send.starting, send.is_answered) = (None, true);
                    self.take_over_engine();
                }
            }
            (Some(EnginePoll::Failed(error)), _) => {
                self.come_back(send, engine_notice(&error));
                return Ok(());
            }
            (Some(EnginePoll::Ready(_)), None) => {
                self.come_back(send, SendNotice::EngineOffline);
                return Ok(());
            }
            (None, _) => {}
        }
        if !self.account.is_still(send.epoch) {
            self.come_back(send, SendNotice::EngineOffline);
            return Ok(());
        }
        loop {
            if !send.is_decided || hold.is_some() {
                let checked = self.checked_send(&send);
                let is_silent = matches!(
                    checked,
                    None | Some(
                        SendCheck::Nothing
                            | SendCheck::Blocked(SendBlockReason::Preflight(PreflightBlockReason::NotReady))
                    )
                );
                match checked {
                    Some(SendCheck::Ready { model, variant }) => {
                        send.prepared.decide_model(model, variant);
                        send.is_decided = true;
                    }
                    // Nothing is said against what was decided.
                    _ if send.is_decided && is_silent => {}
                    None | Some(SendCheck::Nothing) => {
                        self.conversation.waiting.push(send);
                        return Ok(());
                    }
                    Some(SendCheck::Blocked(reason)) => {
                        if send.is_decided || send.is_answered || engine.is_none() || !an_engine_may_help(reason) {
                            self.come_back(send, SendNotice::Blocked(reason));
                            return Ok(());
                        }
                    }
                }
            }
            if let (Some(hold), true) = (hold.take(), send.is_decided) {
                let outdated = held_generation
                    .take()
                    .is_some_and(|generation| engine.as_ref().is_some_and(|e| e.keeps_out_of_the_fence_of(generation)));
                if !outdated {
                    if self.has_to_follow(&mut send) {
                        self.conversation.waiting.push(send);
                        return Ok(());
                    }
                    return self.hand_over(send, move |submission, earlier| hold.send(submission, earlier));
                }
            }
            let Some(engine) = &engine else {
                let Some(prompts) = self.server.prompts().cloned() else {
                    self.come_back(send, SendNotice::EngineOffline);
                    return Ok(());
                };
                return self.hand_over(send, move |submission, earlier| {
                    codepuppy_session::send_prepared(prompts.as_ref(), submission, earlier)
                });
            };
            self.retire_outdated_engine();
            let demand = EngineDemand::user(CONVERSATION_SEND);
            // Before it is known what the message goes out on, the engine is asked for that first.
            let demand = if send.is_decided { demand } else { EngineDemand { subject: demand.subject, ..DISCOVERY } };
            let owner = if !self.windows.contains_key(&send.window)
                && let Some(session) = send.prepared.submission().session_id.clone()
            {
                LeaseOwner::Session { id: session }
            } else {
                LeaseOwner::Window { id: send.window }
            };
            match engine.request(owner, demand) {
                Ok(EngineAnswer::Ready(held)) => {
                    let generation = held.ports().generation;
                    if send.is_decided && engine.keeps_out_of_the_fence_of(generation) {
                        engine.give_back(held);
                        self.conversation.waiting.push(send);
                        return Ok(());
                    }
                    held_generation = Some(generation);
                    hold = Some(EngineHold::new(Arc::clone(engine), held));
                    send.is_answered = true;
                    self.take_over_engine();
                }
                Ok(EngineAnswer::Starting(starting)) => {
                    send.starting = Some(starting);
                    self.conversation.waiting.push(send);
                    return Ok(());
                }
                Err(error) => {
                    self.come_back(send, engine_notice(&error));
                    return Ok(());
                }
            }
        }
    }

    /// Whether `send` waits for a command to end: one that is on its way in its chat, whose message comes first, or
    /// any at all while there is no lane left for the one it may be.
    fn has_to_follow(&self, send: &mut WaitingSend) -> bool {
        let submission = send.prepared.submission();
        let before = submission.session_id.as_ref().and_then(|chat| self.conversation.snapshot().call_in(chat));
        send.follows = before.is_some() || may_call(submission) && self.free_command_lane().is_none();
        send.follows
    }

    fn free_command_lane(&self) -> Option<LaneName> {
        let lanes = LaneName::COMMANDS.into_iter().zip(&self.kernel.lanes.command);
        lanes.into_iter().find(|(_, lane)| lane.pending() == 0).map(|(name, _)| name)
    }

    /// The lane `submission` goes out on, and what one that may be a command waits for there: what the prompt lane
    /// was given before it, for its chat may be of that.
    fn way_out(
        &mut self,
        submission: &PromptSubmissionSnapshot,
    ) -> Result<(LaneName, Option<Receiver<()>>), HostError> {
        let Some(lane) = self.free_command_lane().filter(|_| may_call(submission)) else {
            return Ok((LaneName::Prompt, None));
        };
        let (passed, turn) = mpsc::channel();
        let pass = move || -> Settle<ConversationScope> {
            drop::<Sender<()>>(passed);
            nothing()
        };
        self.submit(Job::on(LaneName::Prompt, pass).within(&[Scope::Account]).lost_untold())?;
        Ok((lane, Some(turn)))
    }

    /// Hands the message of `send` to its lane, which looks at its files and has `call` send it. What the
    /// lane refuses is in the draft again.
    fn hand_over(
        &mut self,
        send: WaitingSend,
        call: impl FnOnce(&PromptSubmissionSnapshot, Option<&SentCommand>) -> PromptReceipt + Send + 'static,
    ) -> Result<(), HostError> {
        let WaitingSend { window, prepared, .. } = send;
        self.kernel.redraw();
        let (sent, prompts) = (prepared.clone(), self.server.prompts().cloned());
        let message = prepared.submission().message_id.clone();
        let check = self.file_check();
        let asked_in = self.windows.contains_key(&window).then_some(window);
        let queued = self.way_out(prepared.submission()).and_then(|(lane, turn)| {
            let job = send_job(lane, asked_in, message.clone(), move || {
                // Its turn is there once the lane let go of the other end.
                if let Some(turn) = turn {
                    turn.recv().ok();
                }
                match (check.holds_back(sent.submission()), &prompts) {
                    (Some(why), _) => PromptReceipt::held_back(why),
                    (None, Some(prompts)) => codepuppy_session::send_what_did_not_arrive(prompts.as_ref(), &sent, call),
                    (None, None) => call(sent.submission(), sent.command()),
                }
            });
            Ok(self.submit(job)?)
        });
        match queued {
            Ok(()) => {
                self.conversation.session.begin_prompt_submission(prepared);
                self.drain_checkpoint_notices();
                // The engine may have it before the host looks again.
                self.note_send(&message);
            }
            Err(_) => self.conversation.session.give_back(prepared),
        }
        queued
    }

    /// The message of `send` does not go out: its chat says `why`, and nothing of it is lost.
    fn come_back(&mut self, send: WaitingSend, why: SendNotice) {
        self.kernel.redraw();
        self.own::<ConversationScope>().say_unsent(send.key().clone(), Some(Unsent::Stopped(why)));
        self.conversation.session.give_back(send.prepared);
    }

    /// Hands `event` to `codepuppy-session`'s single queued-handover state machine and executes each step
    /// it decides (persist-unsent -> withdraw -> probe -> send intact to next engine).
    pub(in crate::application) fn advance_retiring_fence(&mut self, event: QueuedMoveEvent) {
        if self.may_begin().is_err() {
            return;
        }
        let had_stays = self.conversation.snapshot().stays_in_old_fence_count();
        self.conversation.session.apply(codepuppy_session::Command::AdvanceQueuedHandover(event)).ok();
        let steps = self.conversation.session.take_queued_move_steps();
        if !steps.is_empty() || self.conversation.snapshot().stays_in_old_fence_count() != had_stays {
            self.kernel.redraw();
        }
        for step in steps {
            match step {
                QueuedMoveStep::PersistUnsent { generation } => {
                    if self.conversation.kept.has_stored(&self.conversation.snapshot().unsent) {
                        self.advance_retiring_fence(QueuedMoveEvent::UnsentPersisted { generation, saved: true });
                    } else {
                        self.conversation.unsent_is_due();
                        self.store_unsent();
                    }
                }
                QueuedMoveStep::Withdraw { generation, session, item } => {
                    let Some(engine) = self.server.engine().cloned() else { continue };
                    let control = EngineControl::CancelQueued { session: session.clone(), item: item.clone() };
                    let (s2, i2) = (session.clone(), item.clone());
                    let job = Job::on(LaneName::Control, move || -> Settle<ConversationScope> {
                        let result = engine.control_on(generation, &control);
                        Box::new(move |_, standing, effects| {
                            if standing.is_current() {
                                let next = QueuedMoveEvent::WithdrawAnswered { generation, session, item, result };
                                effects.raise(ConversationEffect::QueuedHandover(next));
                            }
                            None
                        })
                    })
                    .within(&[Scope::Account])
                    .lost_untold()
                    .if_lost(move |_, standing, effects| {
                        if standing.is_current() {
                            let next = QueuedMoveEvent::WithdrawAnswered {
                                generation,
                                session: s2,
                                item: i2,
                                result: Err(ControlFailure::Unconfirmed),
                            };
                            effects.raise(ConversationEffect::QueuedHandover(next));
                        }
                    });
                    self.submit(job).ok();
                }
                QueuedMoveStep::Probe { generation, session, message_id, item } => {
                    let Some(engine) = self.server.engine().cloned() else { continue };
                    let (s2, i2) = (session.clone(), item.clone());
                    let job = Job::on(LaneName::Prompt, move || -> Settle<ConversationScope> {
                        let outcome = engine.probe_on(generation, &session, &message_id);
                        Box::new(move |_, standing, effects| {
                            if standing.is_current() {
                                let next = QueuedMoveEvent::ProbeSettled { generation, session, item, outcome };
                                effects.raise(ConversationEffect::QueuedHandover(next));
                            }
                            None
                        })
                    })
                    .within(&[Scope::Account])
                    .lost_untold()
                    .if_lost(move |_, standing, effects| {
                        if standing.is_current() {
                            let next = QueuedMoveEvent::ProbeSettled {
                                generation,
                                session: s2,
                                item: i2,
                                outcome: QueuedProbe::StillUnknown,
                            };
                            effects.raise(ConversationEffect::QueuedHandover(next));
                        }
                    });
                    self.submit(job).ok();
                }
                QueuedMoveStep::SendToNextEngine(prepared) => {
                    let send = WaitingSend::relocating(self.account.epoch(), *prepared);
                    self.followed(send, None);
                }
            }
        }
    }

    /// Takes back the messages that wait and are of a chat `of` names: they were never sent, and what they said is in
    /// their drafts again. The start of the engine goes on only while somebody else waits for it. Returns whether
    /// there were any.
    pub(in crate::application) fn take_back_sends(&mut self, of: impl Fn(&DraftKey) -> bool) -> bool {
        let waiting = std::mem::take(&mut self.conversation.waiting);
        let (taken, waiting): (Vec<_>, Vec<_>) = waiting.into_iter().partition(|send| of(send.key()));
        self.conversation.waiting = waiting;
        let any = !taken.is_empty();
        for send in taken {
            if let (Some(engine), Some(starting)) = (self.server.engine(), &send.starting) {
                engine.cancel(starting);
            }
            self.conversation.session.give_back(send.prepared);
            self.windows.redraw(send.window);
        }
        any
    }

    /// Goes on with every message that waits, in the order they were sent.
    pub(in crate::application) fn follow_waiting_sends(&mut self) {
        let engine = self.server.engine().cloned();
        for send in std::mem::take(&mut self.conversation.waiting) {
            let heard = engine.as_ref().zip(send.starting.as_ref()).map(|(engine, starting)| engine.poll(starting));
            self.followed(send, heard);
        }
    }

    /// Waits for the engine on behalf of every message that waits for one, and goes on with all of them. Off
    /// the frame only. Returns whether one of them got on.
    pub(in crate::application) fn finish_waiting_sends(&mut self) -> bool {
        let before = self.conversation.waiting.len();
        self.follow_waiting_sends();
        let engine = self.server.engine().cloned();
        while let Some(engine) = &engine
            && let Some(first) = self.conversation.waiting.iter().position(WaitingSend::waits_for_engine)
        {
            let send = self.conversation.waiting.remove(first);
            let heard = send.starting.as_ref().map(|starting| match engine.wait(starting) {
                Ok(held) => EnginePoll::Ready(held),
                Err(error) => EnginePoll::Failed(error),
            });
            self.followed(send, heard);
        }
        self.conversation.waiting.len() < before
    }

    /// Goes on with `send`, whose press was long ago: what stops it now is told in its chat.
    fn followed(&mut self, send: WaitingSend, heard: Option<EnginePoll>) {
        let key = send.key().clone();
        if let Err(error) = self.go_on_with(send, heard) {
            self.tell_of_send(key, error);
        }
    }
}

/// What the window says when no engine came up. Asking again would not help where a part of the application is
/// gone, nor where one of this process is not known to have ended: that lets no other start in it.
fn engine_notice(error: &AcquireError) -> SendNotice {
    match (MissingEngine::of(error), error) {
        (Some(MissingEngine::Node), _) => SendNotice::NodeMissing,
        (Some(MissingEngine::Files | MissingEngine::Whole), _) => SendNotice::EngineIncomplete,
        (None, AcquireError::Quarantined | AcquireError::StopTimedOut) => SendNotice::EngineStuck,
        (None, AcquireError::StartFailed(failure)) if !failure.cleaned_up => SendNotice::EngineStuck,
        (None, _) if predecessor_may_run(error) => SendNotice::EngineUnconfirmed,
        (None, _) if chats_were_not_copied(error) => SendNotice::ChatsNotCopied,
        (None, _) => SendNotice::EngineOffline,
    }
}

/// What tests make of a send without an engine.
#[cfg(test)]
impl HostCore {
    /// Sends the draft of `slot` from `window`, and it is admitted at once.
    pub(in crate::application) fn send_and_admit(
        &mut self,
        window: WindowId,
        slot: &DraftKey,
        directory: CanonicalDirectory,
    ) {
        let ids = Arc::clone(&self.kernel.ids);
        let (_, done) = self.with_own::<ConversationScope, _>(|own, effects| {
            let sent = own.session.prepare_prompt_submission(slot, directory, PromptOrigin::Composer, &*ids);
            let sent = sent.unwrap_or_else(|refused| unreachable!("{refused}"));
            let message = sent.submission().message_id.clone();
            own.session.begin_prompt_submission(sent);
            let admission = codepuppy_contracts::session::PromptAdmission::Admitted;
            let receipt = PromptReceipt::from(admission);
            own.prompt_ended(Some(window), &message, receipt, Standing::Current, effects);
        });
        done.unwrap_or_else(|failed| unreachable!("{failed}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::StartFailure;

    #[test]
    fn only_an_engine_that_may_still_run_is_no_reason_to_ask_again() {
        for (error, notice) in [
            (AcquireError::Quarantined, SendNotice::EngineStuck),
            (AcquireError::StopTimedOut, SendNotice::EngineStuck),
            (StartFailure::with_leftovers("engine-not-answering").into(), SendNotice::EngineStuck),
            (StartFailure::clean("engine-predecessor-running").into(), SendNotice::EngineUnconfirmed),
            (StartFailure::clean("engine-exited").into(), SendNotice::EngineOffline),
            (AcquireError::TimedOut, SendNotice::EngineOffline),
            (AcquireError::Invalidated, SendNotice::EngineOffline),
        ] {
            assert_eq!(engine_notice(&error), notice, "{error:?}");
        }
    }
}
