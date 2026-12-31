//! The way of a prompt from its draft to the engine and back (ADR-059, design §4.9 RT-04).
//!
//! All outgoing message lifecycle state lives in [`codepuppy_session::Snapshot::outgoing`] and is
//! driven by [`codepuppy_session::plan_outgoing_steps`]. The host carries out each emitted
//! [`OutgoingStep`] without keeping a competing queue of its own.

use std::sync::mpsc::{self, Receiver, Sender};

use codepuppy_contracts::entities::InboxItemId;
use codepuppy_contracts::models::{PreflightBlockReason, ReasoningVariantId, SendBlockReason};
use codepuppy_models::{ChatChoice, MessageModel, SendPress, SessionBinding};
use codepuppy_session::outgoing::{
    OutgoingWish, OutgoingWorld, PrepareDecision, StepOutcome, an_engine_may_help, may_call,
};
use codepuppy_session::{
    AttachmentRef, HeldBack, ModelPick, OutgoingRecord, OutgoingStep, Ports, Question, QueuedProbe, StartedChat,
    SubmissionRecord, TakenOut, plan_outgoing_steps, probe_outgoing, send_prepared, send_what_did_not_arrive, take_out,
};

use super::*;
use crate::application::begin::NotNow;
use crate::application::engine_events::EngineEffect;
use crate::application::models::{DISCOVERY, saved_default};
use crate::application::receipts::nothing;
use crate::application::workspace::FolderFound;
use crate::composition::engine::{CONVERSATION_SEND, EngineAnswer, EnginePoll, HeldEngine, StartingEngine};
use crate::composition::managed_engine::{MissingEngine, chats_were_not_copied, predecessor_may_run};
use crate::runtime::AcquireError;
use crate::windows::Opening;

pub(super) struct HostSend {
    asked: ChatChoice,
    starting: Option<StartingEngine>,
    is_answered: bool,
}

impl HostSend {
    const fn new(asked: ChatChoice) -> Self {
        Self { asked, starting: None, is_answered: false }
    }

    pub(super) const fn waits_for_engine(&self) -> bool {
        self.starting.is_some()
    }
}

#[derive(Clone, Copy)]
struct SendCtx(Option<WindowId>, Option<EngineGeneration>);

/// The lane something goes out on, and what tells it there that what was before it on the prompt lane is out.
pub(super) type WayOut = (LaneName, Option<Receiver<()>>);

impl Own<'_, ConversationScope> {
    fn prompt_ended(&mut self, ctx: SendCtx, id: &MessageId, r: PromptReceipt, st: Standing, ef: &mut Effects) {
        let SendCtx(win, eng) = ctx;
        let out = self.session.end_outgoing_send(id, eng, r, st.is_current());
        out.call_stopped.into_iter().for_each(|s| ef.raise(EngineEffect::CallStopped(s)));
        out.read_again.into_iter().for_each(|s| ef.raise(EngineEffect::ReadAgain(s)));
        if let Some(k) = out.command_unread {
            self.say_unsent(k, Some(Unsent::Stopped(SendNotice::CommandUnread)));
        }
        if let Some((key, f)) = out.refused_file {
            ef.raise(ConversationEffect::Refused { key, error: HostError::FileRefused(f) });
        }
        if let Some((key, e)) = out.refused_prompt {
            ef.raise(ConversationEffect::Refused { key, error: HostError::PromptRefused(e) });
        }
        out.admitted.then(|| ef.look_again(ConversationEffect::Admitted));
        if out.unconfirmed && win.is_none_or(|w| !self.is_open(w)) {
            ef.look_again(ConversationEffect::GiveUp(id.clone()));
        }
        out.pump.then(|| ef.look_again(ConversationEffect::PumpOutgoing));
    }
}

fn send_job(
    lane: LaneName,
    ctx: SendCtx,
    id: MessageId,
    send: impl FnOnce() -> PromptReceipt + Send + 'static,
) -> Job<ConversationScope> {
    let (sent, unsent) = (id.clone(), id.clone());
    Job::on(lane, move || -> Settle<ConversationScope> {
        let r = send();
        Box::new(move |own, st, ef| {
            own.prompt_ended(ctx, &sent, r, st, ef);
            None
        })
    })
    .asked_in(ctx.0)
    .within(&[Scope::Account])
    .lost_untold()
    .if_lost(move |own, st, ef| own.prompt_ended(ctx, &id, PromptReceipt::unanswered(), st, ef))
    .if_not_begun(move |own, _, _| own.session.prompt_not_sent(&unsent))
}

fn probe_job(
    p: Arc<dyn Ports>,
    of: (&codepuppy_session::Snapshot, &SubmissionRecord),
    w: Option<WindowId>,
    all: bool,
) -> Job<ConversationScope> {
    let (look, id) = (of.0.look_up(of.1), of.1.submission.message_id.clone());
    Job::on(LaneName::Prompt, move || -> Settle<ConversationScope> {
        let found = look.ask(p.as_ref());
        Box::new(move |own, st, ef| {
            if st.is_current()
                && (all || found.is_accepted())
                && own.session.settle_look_up(&id, found) == Ok(ReconcileOutcome::Accepted)
            {
                ef.look_again(ConversationEffect::Admitted);
            }
            None
        })
    })
    .asked_in(w)
    .within(&[Scope::Account])
}

impl ConversationScope {
    fn ensure_host_send(&mut self, id: &MessageId, rec: &OutgoingRecord) {
        let bound = rec.submission.model.as_ref().map(|m| (m, rec.submission.variant.as_ref()));
        let asked = ChatChoice::for_chat(None, bound, rec.key.session.is_some(), None);
        self.host_sends.entry(id.clone()).or_insert_with(|| HostSend::new(asked));
    }

    pub(in crate::application) fn models_changed(&mut self) {
        self.host_sends.values_mut().for_each(|hs| hs.is_answered = false);
    }
}

impl Own<'_, ConversationScope> {
    /// The message of the chat `key` was refused. A window that is in it says so, or the chat keeps it.
    pub(super) fn tell_of_send(&mut self, key: DraftKey, error: HostError, effects: &mut Effects) {
        let win = (self.draft_key(key.window).as_ref() == Some(&key)).then_some(key.window).or_else(|| {
            let s = key.session.as_ref()?;
            self.windows().into_iter().find(|w| self.chat(*w).and_then(|chat| chat.session.as_ref()) == Some(s))
        });
        if let Some(window) = win {
            effects.raise(HostEffect::Tell { window, error });
        } else {
            self.say_unsent(key, Some(Unsent::Refused(error)));
        }
    }

    pub(in crate::application) fn move_new_chat(&mut self, window: WindowId, workspace: &WorkspaceId) {
        if let Some(from) = self.draft_key(window).filter(|f| f.session.is_none() && &f.workspace != workspace) {
            let to = DraftKey { workspace: workspace.clone(), ..from.clone() };
            self.session.apply(codepuppy_session::Command::NewChatMoved { from, to }).ok();
        }
    }
}

impl HostCore {
    pub(super) fn follow_started_chats(&mut self) {
        for started in self.conversation.session.take_started_chats() {
            self.kernel.redraw();
            self.conversation.session.follow_started_outgoing(&started);
            let StartedChat { slot, session } = started;
            self.own::<SystemScope>().chat_is_in(slot.window, &session);
            self.own::<ConversationScope>().chat_became(slot.clone(), session.clone());
            if self.draft_key(slot.window).as_ref() == Some(&slot) {
                self.chat_becomes(slot.window, Some(session));
            }
        }
    }

    pub(in crate::application) fn leave_started_chat(&mut self, window: WindowId, workspace: WorkspaceId) {
        let slot = DraftKey { window, workspace, session: None };
        if let Some(session) = self.conversation.session.leave_here_or_unanswered(&slot) {
            self.own::<SystemScope>().chat_is_in(window, &session);
            self.own::<ConversationScope>().chat_became(slot, session);
        }
    }

    /// Sends what is in the composer of `key`, or the message `aside` that is set aside there as it was sent.
    pub(in crate::application) fn submit_prompt(
        &mut self,
        aside: Option<&InboxItemId>,
        key: DraftKey,
        dir: CanonicalDirectory,
        how: PromptDelivery,
    ) -> Result<(), HostError> {
        self.send_beside(key, dir, how, |session, key, shown| match aside {
            Some(of) => session.lift(key, of, shown).ok_or(HostError::NoChatSession),
            None => Ok(()),
        })
        .map(drop)
    }

    /// Has the last turn of the chat `key` go on, whatever is in the composer there.
    pub(in crate::application) fn continue_turn(
        &mut self,
        key: DraftKey,
        dir: CanonicalDirectory,
    ) -> Result<(), HostError> {
        let words = self.kernel.text(Message::ConversationGoesOn);
        self.send_beside(key, dir, PromptDelivery::Queue, |session, key, shown| {
            session.lift_to_go_on(key, &words, shown);
            Ok(())
        })
        .map(drop)
    }

    /// The user presses for a question of the application now, which is asked once its folder was looked up.
    pub(in crate::application) fn press_to_ask(&mut self, words: (String, Vec<AttachmentRef>)) -> Question {
        self.follow_waiting_sends();
        let asked = ChatChoice::for_chat(None, None, false, saved_default(&self.settings.shared_snapshot()));
        let (model, verdict) = self.message_model(None, &asked, None);
        self.conversation.session.press_to_ask(words, model, verdict.map(|said| said.is_ok()))
    }

    /// Has the assistant asked `words` for the user, who presses for it in `window`, about something in `folder`.
    pub(in crate::application) fn ask_about(
        &mut self,
        window: WindowId,
        folder: CanonicalDirectory,
        words: (String, Vec<AttachmentRef>),
    ) -> Result<(), HostError> {
        let (question, session) = (self.press_to_ask(words), &self.conversation.session);
        let is_it = |before: &Question| session.is_asked_already(before, &question);
        let state = self.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        if !state.opening.iter().any(|next| matches!(next, Opening::Question { question, .. } if is_it(question))) {
            state.opening.push_back(Opening::Question { folder, question });
            self.open_waiting(window);
        }
        Ok(())
    }

    /// Asks the assistant `question` for the user, in a chat of its own that `window` shows from now on, in the folder
    /// that was `found` for it. When it cannot go out the window is in the new chat there, which says why.
    pub(in crate::application) fn ask_assistant(&mut self, window: WindowId, question: Question, found: FolderFound) {
        let asked = found.and_then(|(workspace, dir)| {
            self.leave_started_chat(window, workspace.clone());
            self.enter_chat(window, workspace.clone(), dir.clone(), None);
            self.enter_page(window, Surface::Conversation);
            let slot = DraftKey { window, workspace, session: None };
            let chat = self.kernel.ids.mint_session_id().map_err(SessionError::from)?;
            self.send_beside(slot, dir, PromptDelivery::Queue, |session, slot, _| {
                session.lift_to_ask(slot, question, chat);
                Ok(())
            })
        });
        match asked {
            Ok(Some(session)) => {
                let slot = self.draft_key(window).map(|slot| DraftKey { session: Some(session.clone()), ..slot });
                // The engine gets it with the question and has nothing of it to read before.
                let started = slot.map(|slot| StartedChat { slot, session: session.clone() });
                self.conversation.became.extend(started);
                self.own::<SystemScope>().chat_is_in(window, &session);
                self.chat_becomes(window, Some(session));
            }
            Ok(None) => {}
            Err(error) => self.windows.tell(window, error),
        }
    }

    /// Sends what is in the composer of `key` after `lift`, which gets the model that is shown there. Returns the chat it
    /// began beside that of the composer.
    fn send_beside(
        &mut self,
        key: DraftKey,
        dir: CanonicalDirectory,
        how: PromptDelivery,
        lift: impl FnOnce(&mut SessionService, &DraftKey, Option<ModelPick>) -> Result<(), HostError>,
    ) -> Result<Option<SessionId>, HostError> {
        self.follow_waiting_sends();
        let shown = self.models.resolved_for(&self.chat_choice(&key, &self.settings.shared_snapshot()));
        let shown = shown.executable_target.map(|model| ModelPick { model, variant: shown.variant });
        lift(&mut self.conversation.session, &key, shown)?;
        let sent = self.send_composed(key, dir, how);
        let begun = self.conversation.session.lower();
        self.follow_waiting_sends();
        sent.map(|()| begun)
    }

    fn send_composed(&mut self, key: DraftKey, dir: CanonicalDirectory, how: PromptDelivery) -> Result<(), HostError> {
        self.draft_passes(&key)?;
        let (words, asked) = (self.draft_words(&key), self.chat_choice(&key, &self.settings.shared_snapshot()));
        let ((model, variant), decided) = match self.press_of_send(&key, &asked) {
            SendPress::Nothing => return Ok(()),
            SendPress::Goes(model) => (model, true),
            SendPress::Waits(model) => (model, false),
            SendPress::Stays(r) => {
                self.own::<ConversationScope>().say_unsent(key, Some(Unsent::Stopped(SendNotice::Blocked(r))));
                return Ok(());
            }
        };
        if decided
            && self.server.live().is_some_and(|e| !e.fence_taken_back)
            && codepuppy_session::slash_call(&words).is_none()
        {
            self.kernel.lanes.prompt.has_room()?;
        }
        self.conversation.unsent_read(&key);
        let outdated = self.outdated_lines(&key);
        let (session, ids) = (&mut self.conversation.session, &*self.kernel.ids);
        session.look_at_files(&key, &codepuppy_engine::version_now);
        let id = session.prepare_outgoing_submission(&key, (model, variant, decided), dir, how, ids, &outdated)?;
        self.note_files(&id);
        self.conversation.host_sends.insert(id, HostSend::new(asked));
        Ok(())
    }

    /// What becomes of what is in the composer of `key`, sent now on what was `asked`: a file or a comment alone goes as
    /// words do. A question that was pressed for elsewhere has left where it could stay.
    pub(in crate::application) fn press_of_send(&self, key: &DraftKey, asked: &ChatChoice) -> SendPress {
        if !self.conversation.has_a_draft(key) || self.may_begin() == Err(NotNow::Ending) {
            return SendPress::Nothing;
        }
        SendPress::of(self.message_model(Some(key), asked, None), |reason| {
            self.conversation.session.is_sent_by_its_press(key)
                || (an_engine_may_help(reason) && self.server.engine().is_some())
        })
    }

    fn message_model(
        &self,
        key: Option<&DraftKey>,
        asked: &ChatChoice,
        decided: Option<(&EngineModelRef, Option<&ReasoningVariantId>)>,
    ) -> (MessageModel, Option<Result<(), SendBlockReason>>) {
        let mut asked = asked.clone();
        let mut history_due = false;
        let chat = key.and_then(|key| Some((key, key.session.as_ref()?)));
        if let (None, Some(SessionBinding::Unknown), Some((key, session))) = (&asked.explicit, &asked.session, chat) {
            if let Some((model, variant)) = self.conversation.snapshot().bound_model(key) {
                (asked.session, asked.variant) = (Some(SessionBinding::Model(model.clone())), variant.cloned());
            } else {
                history_due = self.server.is_history_due(session);
            }
        }
        let (choice, verdict) = self.models.message_model(&asked, decided);
        if self.may_begin().is_err() || history_due {
            return (choice, None);
        }
        let awaits_account = verdict == Some(Err(SendBlockReason::Preflight(PreflightBlockReason::NotReady)))
            && !self.models.is_unknown()
            && self.is_reading_account_status();
        (choice, (!awaits_account).then_some(verdict).flatten())
    }

    fn refuse_unsendable_here(&mut self, id: &MessageId, rec: &OutgoingRecord) -> bool {
        if !rec.place.is_here() || rec.is_from_restart() || !matches!(rec.wish, OutgoingWish::None | OutgoingWish::Now)
        {
            return false;
        }
        let asked = self.conversation.host_sends.get(id).map(|h| h.asked.clone()).unwrap_or_default();
        let (_, Some(Err(r))) = self.message_model(Some(&rec.key), &asked, rec.decided_model()) else { return false };
        (!an_engine_may_help(r)).then(|| self.come_back_outgoing(id, Some(SendNotice::Blocked(r)))).is_some()
    }

    pub(in crate::application) fn submit_reconcile(&mut self, w: WindowId, key: DraftKey) -> Result<(), HostError> {
        if let (Some(p), Some(r)) =
            (self.server.prompts().cloned(), self.conversation.snapshot().latest_submission(&key))
        {
            self.submit(probe_job(p, (self.conversation.snapshot(), r), Some(w), true))?;
        }
        Ok(())
    }

    /// Asks what became of the messages without an answer whose chat has something new. A question the lane does not
    /// take is asked at the next look: the chat may never have anything new again.
    pub(in crate::application) fn look_for_lost(&mut self) {
        let Some(prompts) = self.server.prompts().cloned() else { return };
        for id in self.conversation.session.take_lost() {
            let snapshot = self.conversation.snapshot();
            let Some(r) = snapshot.submissions.get(&id) else { continue };
            if self.submit(probe_job(Arc::clone(&prompts), (snapshot, r), None, false)).is_err() {
                self.conversation.session.is_still_lost(id);
            }
        }
    }

    pub(in crate::application) fn give_up_unconfirmed(&self, window: WindowId) {
        self.conversation.snapshot().unconfirmed_in_window(window).for_each(|id| self.give_up(id));
    }

    pub(super) fn give_up(&self, id: &MessageId) {
        let sent = self.conversation.snapshot().submissions.get(id);
        if let Some((engine, chat)) = self.server.engine().zip(sent.and_then(|r| r.submission.session_id.as_ref())) {
            engine.prompt_given_up(chat, id);
        }
    }

    pub(super) fn prompt_admitted(&mut self) {
        self.kernel.mark(StartupMilestone::FirstMessageAdmitted);
        self.follow_started_chats();
    }

    /// The way of what may take long, or wait for the next engine: a lane of its own as long as one is free, behind what
    /// waits on the prompt lane now.
    pub(super) fn way_beside(&mut self) -> Result<WayOut, HostError> {
        let Some(lane) = self.kernel.lanes.free_command() else { return Ok((LaneName::Prompt, None)) };
        let (passed, turn) = mpsc::channel();
        let pass = move || -> Settle<ConversationScope> {
            drop::<Sender<()>>(passed);
            nothing()
        };
        self.submit(Job::on(LaneName::Prompt, pass).within(&[Scope::Account]).lost_untold())?;
        Ok((lane, Some(turn)))
    }

    fn cancel_starting(&mut self, id: &MessageId) {
        let starting = self.conversation.host_sends.remove(id).and_then(|hs| hs.starting);
        release_starting(self.server.engine(), starting);
    }

    fn come_back_outgoing(&mut self, id: &MessageId, why: Option<SendNotice>) {
        let key = why.is_some().then(|| self.conversation.snapshot().outgoing.get(id).map(|r| r.key.clone())).flatten();
        self.cancel_starting(id);
        self.kernel.redraw();
        if let (Some(key), Some(why)) = (key, why) {
            self.own::<ConversationScope>().say_unsent(key, Some(Unsent::Stopped(why)));
        }
        self.conversation.session.finish_outgoing_return_to_draft(id);
    }

    fn fail_waiting_here(&mut self, err: &AcquireError) {
        let why = engine_notice(err);
        for (id, r) in self.conversation.snapshot().here_ids() {
            self.come_back_outgoing(&id, (!r).then_some(why));
        }
    }

    pub(in crate::application) fn take_back_sends(&mut self, of: impl Fn(&DraftKey) -> bool) -> bool {
        let taken = self.conversation.session.take_back_here_matching(of);
        self.were_taken_back(&taken)
    }

    /// The messages `taken` are in their drafts again, or on the way there. Returns whether it is any.
    pub(super) fn were_taken_back(&mut self, taken: &[(MessageId, WindowId)]) -> bool {
        let mut released = Vec::new();
        for (id, window) in taken {
            released.extend(self.conversation.host_sends.remove(id).and_then(|hs| hs.starting));
            self.windows.redraw(*window);
        }
        (!taken.is_empty()).then(|| self.follow_waiting_sends());
        released.into_iter().for_each(|s| release_starting(self.server.engine(), Some(s)));
        !taken.is_empty()
    }

    /// Something holds the engine a message waits for `since` then, if it is that.
    fn note_held(&mut self, since: Option<MonotonicInstant>) {
        let has_way = self.kernel.lanes.free_command().is_some();
        since.into_iter().for_each(|since| self.conversation.session.engine_is_held(since, has_way));
    }

    /// The engine that runs for `id`, which holds none until it is handed over.
    fn engine_for(&mut self, id: &MessageId, rec: &OutgoingRecord, demand: EngineDemand) -> Option<EngineGeneration> {
        if self.conversation.is_starting() {
            return None;
        }
        let lazy = self.server.engine()?.clone();
        let owner = match (self.windows.contains_key(&rec.key.window), rec.submission.session_id.clone()) {
            (false, Some(id)) => LeaseOwner::Session { id },
            _ => LeaseOwner::Window { id: rec.key.window },
        };
        match lazy.request_since(owner, demand, rec.held_since().unwrap_or_else(|| self.kernel.clock.monotonic())) {
            Ok(EngineAnswer::Ready(held)) => {
                let runs = held.ports().generation;
                self.engine_runs_for(id, &lazy, held);
                return Some(runs);
            }
            Ok(EngineAnswer::Starting(s)) => {
                let held = s.waits_since();
                if let Some(hs) = self.conversation.host_sends.get_mut(id) {
                    hs.starting = Some(s);
                }
                self.note_held(held);
            }
            Err(err) => self.fail_waiting_here(&err),
        }
        None
    }

    /// The engine `id` asked for runs, and is let go of again: a message holds one only as it is handed over, or what
    /// keeps it here would keep the engine from making room for the next one.
    fn engine_runs_for(&mut self, id: &MessageId, lazy: &LazyEngine, held: HeldEngine) {
        lazy.give_back(held);
        if let Some(hs) = self.conversation.host_sends.get_mut(id) {
            (hs.starting, hs.is_answered) = (None, true);
        }
        self.take_over_engine();
    }

    fn settle_engine_poll(&mut self, id: &MessageId, poll: EnginePoll, lazy: &LazyEngine) {
        match poll {
            EnginePoll::Starting => {}
            EnginePoll::Ready(held) => self.engine_runs_for(id, lazy, held),
            EnginePoll::Failed(err) => self.fail_waiting_here(&err),
        }
    }

    /// Has every message that is on its way take its next step. A loss of the engine is heard of first: after it
    /// nothing goes out that the user does not send.
    pub(in crate::application) fn follow_waiting_sends(&mut self) {
        if let Some(lost) = self.server.take_loss() {
            self.conversation.session.engine_lost(lost);
        }
        // Whose the messages are is known before any engine is asked for one or gets one, or that nobody can read that.
        let is_known = self.start.account_known();
        if is_known {
            let seen = match self.account.is_sign_in_unreadable() {
                true => codepuppy_session::Command::AccountUnread,
                false => codepuppy_session::Command::AccountIs(self.account.here()),
            };
            self.conversation.session.apply(seen).ok();
        }
        self.tell_of_returned();
        self.follow_never_begun();
        if self.may_begin().is_err() || !is_known {
            return;
        }
        // A window that made one of them is told; there is none that asks now.
        self.follow_turns(None).ok();
        let ids: Vec<MessageId> = self.conversation.host_sends.keys().cloned().collect();
        let lazy = self.server.engine().cloned();
        for id in ids {
            if !self.conversation.snapshot().outgoing.contains_key(&id) {
                self.cancel_starting(&id);
            } else {
                let starting = self.conversation.host_sends.get(&id).and_then(|sent| sent.starting.as_ref());
                if let Some((l, poll)) = lazy.as_ref().zip(starting).map(|(l, s)| (l, l.poll(s))) {
                    self.settle_engine_poll(&id, poll, l);
                }
                if self.conversation.host_sends.get(&id).is_some_and(HostSend::waits_for_engine)
                    && let Some(rec) = self.conversation.snapshot().outgoing.get(&id).cloned()
                {
                    self.refuse_unsendable_here(&id, &rec);
                }
            }
        }
        if !self.conversation.snapshot().has_a_next_step() {
            return;
        }
        let mut starting = self.conversation.host_sends.values().filter_map(|sent| sent.starting.as_ref());
        let is_held = starting.any(|starting| starting.waits_since().is_some());
        self.note_held(is_held.then(|| self.kernel.clock.monotonic()));
        for _ in 0..3 {
            let (now_ms, cur) = (self.kernel.clock.monotonic().nanos() / 1_000_000, self.server.live());
            self.conversation.session.note_engines(self.server.generation(), cur);
            let steps = {
                let (snap, starting) = (self.conversation.snapshot(), self.conversation.is_starting());
                let has_way = self.kernel.lanes.free_command().is_some();
                let blocked = |_: &MessageId, r: &OutgoingRecord| starting || snap.has_to_follow(r, has_way);
                let w = OutgoingWorld {
                    now_ms,
                    current_engine: cur,
                    engines: &snap.engines,
                    may_start: self.server.engine().map(|engine| !engine.stays_down()),
                    blocked_by_call: &blocked,
                };
                plan_outgoing_steps(&snap.outgoing, &w)
            };
            if steps.is_empty() || !steps.into_iter().fold(false, |acc, s| acc | self.execute_outgoing_step(s, now_ms))
            {
                break;
            }
        }
    }

    fn run_step_job(
        &mut self,
        lane: LaneName,
        id: Option<&MessageId>,
        now_ms: u64,
        lost: StepOutcome,
        work: impl FnOnce() -> StepOutcome + Send + 'static,
    ) {
        // The step ends in any case. What is heard once another account is there says nothing of its messages.
        let (unheard, refused) = (lost.clone(), lost.clone());
        let job = Job::on(lane, move || -> Settle<ConversationScope> {
            let out = work();
            Box::new(move |own, st, ef| {
                own.session.settle_step_outcome(if st.is_current() { out } else { unheard }, now_ms);
                ef.look_again(ConversationEffect::PumpOutgoing);
                None
            })
        })
        .within(&[Scope::Account])
        .lost_untold()
        .if_lost(move |own, _, ef| {
            own.session.settle_step_outcome(lost, now_ms);
            ef.look_again(ConversationEffect::PumpOutgoing);
        });
        if self.submit(job).is_err() {
            match id {
                Some(id) => self.conversation.session.outgoing_step_not_begun(id, now_ms),
                None => self.conversation.session.settle_step_outcome(refused, now_ms),
            }
        }
    }

    fn execute_outgoing_step(&mut self, step: OutgoingStep, now_ms: u64) -> bool {
        if !matches!(step, OutgoingStep::PrepareEngine { .. } | OutgoingStep::Send { .. }) {
            if let OutgoingStep::DropLocal { id } | OutgoingStep::ReturnToDraft { id } = &step {
                self.cancel_starting(id);
            }
            self.conversation.session.begin_outgoing_step(&step);
        }
        match &step {
            OutgoingStep::DropLocal { .. } | OutgoingStep::ReturnToDraft { .. } | OutgoingStep::ResetToHere { .. } => {
                self.kernel.redraw();
                matches!(step, OutgoingStep::ResetToHere { .. }) || self.conversation.waiting() > 0
            }
            OutgoingStep::PrepareEngine { id } => self.prepare_outgoing_engine(id),
            OutgoingStep::Save { id, for_engine } => {
                let is_there = match self.commit_unsent_on_host(Some((id.clone(), *for_engine, now_ms))) {
                    // The disk has it as it is.
                    Ok((None, _)) => true,
                    Err(()) if self.conversation.kept.takes_nothing() => false,
                    // The write says itself how it ended.
                    Ok((Some(_), _)) => return false,
                    Err(()) => {
                        self.conversation.session.outgoing_step_not_begun(id, now_ms);
                        return false;
                    }
                };
                self.conversation.session.settle_outgoing_save(id, *for_engine, is_there, now_ms);
                is_there
            }
            OutgoingStep::Send { id, engine } => self.execute_outgoing_send(id, *engine, now_ms),
            OutgoingStep::Withdraw { id, engine, session, item } => {
                let (g, ctl) = (*engine, EngineControl::CancelQueued { session: session.clone(), item: item.clone() });
                let Some(l) = self.server.engine().cloned() else {
                    let res = self.server.control().map_or(Err(ControlFailure::EngineOffline), |c| c.control(&ctl));
                    self.conversation.session.settle_outgoing_withdraw(id, g, res, now_ms);
                    return true;
                };
                let (i1, i2) = (id.clone(), id.clone());
                self.run_step_job(LaneName::Control, Some(id), now_ms, StepOutcome::lost_withdraw(i1, g), move || {
                    let result = l.ask_on(g, |engine| engine.control.control(&ctl));
                    StepOutcome::Withdrawn {
                        id: i2,
                        engine: g,
                        result: result.unwrap_or(Err(ControlFailure::EngineOffline)),
                    }
                });
                false
            }
            OutgoingStep::Ask { id, engine, .. } => {
                let g = *engine;
                let asked = self.conversation.snapshot().prepared(id);
                let Some(asked) = asked else { return false };
                let Some(l) = self.server.engine().cloned() else {
                    let ports = self.server.prompts();
                    let out = ports.map_or(QueuedProbe::StillUnknown, |p| probe_outgoing(p.as_ref(), &asked));
                    let rev = self.conversation.snapshot().engines.is_revoked(g);
                    self.conversation.session.settle_outgoing_ask(id, g, out, rev, now_ms);
                    self.follow_never_begun();
                    return true;
                };
                let (i1, i2) = (id.clone(), id.clone());
                self.run_step_job(LaneName::Prompt, Some(id), now_ms, StepOutcome::lost_ask(i1, g), move || {
                    let probe = l.ask_on(g, |engine| probe_outgoing(engine.prompts.as_ref(), &asked));
                    let probe = probe.unwrap_or(QueuedProbe::StillUnknown);
                    let rev = l.running_generation() == Some(g) && l.keeps_out_of_the_fence_of(g);
                    StepOutcome::Asked { id: i2, engine: g, probe, fence_revoked: rev }
                });
                false
            }
            OutgoingStep::TakeOut { chat, engine } => {
                let (g, of, left) = (*engine, chat.clone(), self.conversation.snapshot().left_in(chat));
                let is_done = move |taken| StepOutcome::TakenOut { chat: of.clone(), engine: g, taken };
                let Some(l) = self.server.engine().cloned() else {
                    let ports = self.server.prompts().zip(self.server.control());
                    let taken = ports.map(|(p, c)| take_out(p.as_ref(), c.as_ref(), chat, &left));
                    self.conversation.session.settle_step_outcome(is_done(taken.unwrap_or_default()), now_ms);
                    return true;
                };
                let chat = chat.clone();
                self.run_step_job(LaneName::Control, None, now_ms, is_done(TakenOut::default()), move || {
                    let taken =
                        l.ask_on(g, |engine| take_out(engine.prompts.as_ref(), engine.control.as_ref(), &chat, &left));
                    is_done(taken.unwrap_or_default())
                });
                false
            }
        }
    }

    fn verify_outgoing_model(&mut self, id: &MessageId, rec: &OutgoingRecord, ans: bool) -> Option<bool> {
        let asked = self.conversation.host_sends.get(id).map(|h| h.asked.clone()).unwrap_or_default();
        let nothing = !rec.says_something() || self.may_begin() == Err(NotNow::Ending);
        let (model, verdict) = self.message_model(Some(&rec.key), &asked, rec.decided_model());
        let (runs, blocked) = verdict.filter(|_| !nothing).map_or((false, None), |said| (said.is_ok(), said.err()));
        let model = runs.then_some(model);
        match rec.evaluate_send_check(model, blocked, nothing, ans, self.server.engine().is_some()) {
            PrepareDecision::DecideModel(m, v) => {
                self.conversation.session.decide_outgoing_model(id, m, v);
                Some(true)
            }
            PrepareDecision::Proceed => Some(false),
            PrepareDecision::Wait => None,
            PrepareDecision::Refuse(r) => {
                self.come_back_outgoing(id, Some(SendNotice::Blocked(r)));
                None
            }
        }
    }

    fn prepare_outgoing_engine(&mut self, id: &MessageId) -> bool {
        let Some(rec) = self.conversation.snapshot().outgoing.get(id).cloned() else { return false };
        self.conversation.ensure_host_send(id, &rec);
        if rec.is_from_restart() {
            if self.server.engine().is_some() {
                self.chat_waits_for_engine(rec.submission.session_id.clone());
            } else if self.server.prompts().is_none() {
                self.come_back_outgoing(id, None);
            }
            return false;
        }
        let ans = self.conversation.host_sends.get(id).is_some_and(|h| h.is_answered);
        let Some(changed) = self.verify_outgoing_model(id, &rec, ans) else { return false };
        if changed {
            return true;
        }
        if self.server.engine().is_none() {
            let has_p = self.server.prompts().is_some();
            (!has_p).then(|| self.come_back_outgoing(id, Some(SendNotice::EngineOffline)));
            return rec.is_model_decided() && has_p;
        }
        self.retire_outdated_engine();
        let d = EngineDemand::user(CONVERSATION_SEND);
        let demand = if rec.is_model_decided() { d } else { EngineDemand { subject: d.subject, ..DISCOVERY } };
        if self.engine_for(id, &rec, demand).is_none() {
            return false;
        }
        rec.is_model_decided() || self.verify_outgoing_model(id, &rec, true).is_some()
    }

    /// Hands `id` over to the engine of `target_gen`, which it holds once it is its turn. Returns whether its next step
    /// is another one by now.
    fn execute_outgoing_send(&mut self, id: &MessageId, target_gen: EngineGeneration, now_ms: u64) -> bool {
        let Some(rec) = self.conversation.snapshot().outgoing.get(id).cloned() else { return false };
        self.conversation.ensure_host_send(id, &rec);
        let asked_in = self.windows.contains_key(&rec.key.window).then_some(rec.key.window);
        if self.refuse_unsendable_here(id, &rec) {
            return false;
        }
        let (lazy, prompts) = (self.server.engine().cloned(), self.server.prompts().cloned());
        if lazy.is_some() {
            let runs = self.engine_for(id, &rec, EngineDemand::user(CONVERSATION_SEND));
            let Some(runs) = runs else { return false };
            if self.conversation.snapshot().outgoing.get(id) != Some(&rec) {
                // The host took that engine over just now, which had every message take its step, this one too.
                return true;
            }
            if runs != target_gen {
                self.conversation.session.begin_outgoing_step(&OutgoingStep::ResetToHere { id: id.clone() });
                return true;
            }
            match self.verify_outgoing_model(id, &rec, true) {
                None => return false,
                // It goes out as another one than the disk has.
                Some(true) => return true,
                Some(false) => {}
            }
        } else if prompts.is_none() {
            self.come_back_outgoing(id, Some(SendNotice::EngineOffline));
            return false;
        }
        self.conversation.session.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: target_gen });
        let way = if may_call(&rec.submission) { self.way_beside() } else { Ok((LaneName::Prompt, None)) };
        let Ok((lane, turn)) = way else {
            self.conversation.session.outgoing_step_not_begun(id, now_ms);
            return false;
        };
        let Some(mut sent) = self.conversation.snapshot().prepared(id) else { return false };
        let check = FileCheck::of(self.approvals.protected());
        let job = send_job(lane, SendCtx(asked_in, Some(target_gen)), id.clone(), move || {
            turn.into_iter().for_each(|t| _ = t.recv());
            let (files, why) = sent.looks_last(codepuppy_engine::read_as_pressed, || check.holds_back(&rec));
            // Not before it is its turn: what is before it may wait for this engine to end.
            let engine = why.is_none().then(|| lazy.map(|lazy| lazy.hold(target_gen))).flatten();
            let receipt = match (why, engine, &prompts) {
                (Some(why), ..) => PromptReceipt::held_back(why),
                (_, Some(None), _) => PromptReceipt::held_back(HeldBack::OldFence),
                (_, _, None) => PromptReceipt::unanswered(),
                (_, engine, Some(p)) => {
                    send_what_did_not_arrive(p.as_ref(), &sent, |sub, looked| match engine.flatten() {
                        Some(engine) => engine.send(sub, looked),
                        None => send_prepared(p.as_ref(), sub, looked),
                    })
                }
            };
            PromptReceipt { files, ..receipt }
        });
        let Ok(_) = self.submit(job) else {
            self.conversation.session.outgoing_step_not_begun(id, now_ms);
            return false;
        };
        self.kernel.redraw();
        self.with_own::<ConversationScope, _>(|own, effects| own.tell_of_checkpoints(effects)).1.ok();
        self.note_send(id);
        false
    }

    pub(in crate::application) fn finish_waiting_sends(&mut self) -> bool {
        let before = self.conversation.waiting();
        if before == 0 && !self.conversation.is_starting() {
            return false;
        }
        self.follow_waiting_sends();
        let Some(engine) = self.server.engine().cloned() else { return self.conversation.waiting() < before };
        let mut progressed = false;
        while let Some((id, s)) =
            self.conversation.host_sends.iter_mut().find_map(|(id, hs)| Some((id.clone(), hs.starting.take()?)))
        {
            progressed = true;
            self.settle_engine_poll(&id, engine.wait(&s).map_or_else(EnginePoll::Failed, EnginePoll::Ready), &engine);
            self.follow_waiting_sends();
        }
        progressed || self.conversation.waiting() < before
    }
}

fn release_starting(engine: Option<&Arc<LazyEngine>>, starting: Option<StartingEngine>) {
    if let (Some(e), Some(s)) = (engine, starting) {
        match e.poll(&s) {
            EnginePoll::Ready(h) => e.give_back(h),
            EnginePoll::Starting => e.cancel(&s),
            EnginePoll::Failed(_) => {}
        }
    }
}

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

#[cfg(test)]
impl HostCore {
    /// Attaches `clip`, in which is `content`, with the transcript that was made of that.
    pub(in crate::application) fn attach_transcribed(
        &mut self,
        slot: &DraftKey,
        (clip, content): (codepuppy_session::AttachmentRef, codepuppy_contracts::primitives::Sha256Digest),
        said: &str,
    ) -> Result<(), codepuppy_session::DomainError> {
        use codepuppy_session::{Command, PrefetchKey, TranscriptPrefetchState};
        let prefetch = PrefetchKey { workspace: slot.workspace.clone(), digest: content };
        let state = TranscriptPrefetchState::Ready { transcript_summary: said.to_owned(), segment_count: 1 };
        let session = &mut self.conversation.session;
        session.apply(Command::AttachToDraft { key: slot.clone(), attachment: clip, content: Some(content) })?;
        // Nobody has to make it any more.
        session.take_effects();
        session.apply(Command::TranscriptProgress { prefetch, state }).map(|_| ())
    }

    pub(in crate::application) fn begin_send(&mut self, slot: &DraftKey, directory: CanonicalDirectory) -> MessageId {
        let ids = Arc::clone(&self.kernel.ids);
        let session = &mut self.conversation.session;
        let sent = session.prepare_prompt_submission(slot, directory, codepuppy_session::PromptOrigin::Composer, &*ids);
        let sent = sent.unwrap_or_else(|refused| unreachable!("{refused}"));
        let message = sent.submission().message_id.clone();
        session.begin_prompt_submission(sent);
        message
    }

    pub(in crate::application) fn end_send(
        &mut self,
        window: WindowId,
        message: &MessageId,
        receipt: impl Into<PromptReceipt>,
    ) {
        let (_, done) = self.with_own::<ConversationScope, _>(|own, effects| {
            let sent_in = SendCtx(Some(window), None);
            own.prompt_ended(sent_in, message, receipt.into(), Standing::Current, effects);
        });
        done.unwrap_or_else(|failed| unreachable!("{failed}"));
    }

    /// An engine that runs took in what the composer of `slot` says, and has it in the chat by now.
    pub(in crate::application) fn send_and_admit(
        &mut self,
        window: WindowId,
        slot: &DraftKey,
        directory: CanonicalDirectory,
    ) {
        use codepuppy_session::timeline::{EventSeq, LiveEvent, MessageRole, TimelineEvent};

        let message = self.begin_send(slot, directory);
        let session = self.conversation.snapshot().submissions[&message].submission.session_id.clone();
        self.end_send(window, &message, codepuppy_contracts::session::PromptAdmission::Admitted);
        let event = TimelineEvent::MessageStarted { message_id: message, role: MessageRole::User, turn_id: None };
        let live = LiveEvent { generation: EngineGeneration::new(1), seq: EventSeq::new(1), event };
        self.conversation.session.apply_live_event(session.unwrap_or_else(|| unreachable!("it has no chat")), live);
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
