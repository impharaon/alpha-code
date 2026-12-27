//! The way of a prompt from its draft to the engine and back (ADR-059, design §4.9 RT-04).
//!
//! All outgoing message lifecycle state lives in [`codepuppy_session::Snapshot::outgoing`] and is
//! driven by [`codepuppy_session::plan_outgoing_steps`]. The host carries out each emitted
//! [`OutgoingStep`] without keeping a competing queue of its own.

use std::sync::mpsc::{self, Receiver, Sender};

use codepuppy_contracts::entities::InboxItemId;
use codepuppy_contracts::models::{PreflightBlockReason, ReasoningVariantId, SendBlockReason};
use codepuppy_contracts::session::PromptSubmissionSnapshot;
use codepuppy_models::{ChatChoice, MessageModel, SessionBinding};
use codepuppy_session::outgoing::{
    OutgoingPlace, OutgoingWish, OutgoingWorld, PrepareDecision, StepOutcome, an_engine_may_help, may_call,
    submission_words,
};
use codepuppy_session::{
    EnginePresence, Looked, ModelPick, OutgoingRecord, OutgoingStep, Ports, QueuedProbe, StartedChat, SubmissionRecord,
    plan_outgoing_steps, probe_outgoing,
};

use super::*;
use crate::application::begin::NotNow;
use crate::application::engine_events::EngineEffect;
use crate::application::models::DISCOVERY;
use crate::application::receipts::nothing;
use crate::composition::engine::{CONVERSATION_SEND, EngineAnswer, EnginePoll, HeldEngine, StartingEngine};
use crate::composition::managed_engine::{MissingEngine, chats_were_not_copied, predecessor_may_run};
use crate::runtime::AcquireError;

pub(super) struct HostSend {
    epoch: AccountEpoch,
    asked: ChatChoice,
    starting: Option<StartingEngine>,
    is_answered: bool,
}

impl HostSend {
    const fn new(epoch: AccountEpoch, asked: ChatChoice) -> Self {
        Self { epoch, asked, starting: None, is_answered: false }
    }

    pub(super) const fn waits_for_engine(&self) -> bool {
        self.starting.is_some()
    }
}

#[derive(Clone, Copy)]
struct SendCtx(Option<WindowId>, Option<EngineGeneration>);

type SendCall = Box<dyn FnOnce(&PromptSubmissionSnapshot, Option<Looked<'_>>) -> PromptReceipt + Send>;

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
    let (sub, id) = (of.1.submission.clone(), of.1.submission.message_id.clone());
    let cmd = of.0.command_of(&id).cloned();
    Job::on(LaneName::Prompt, move || -> Settle<ConversationScope> {
        let found = codepuppy_session::probe_submission(p.as_ref(), &sub, cmd.as_ref());
        Box::new(move |own, st, ef| {
            if st.is_current()
                && (all || found == ReconcileOutcome::Accepted)
                && own.session.settle_reconcile_probe(&id, found) == Ok(ReconcileOutcome::Accepted)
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
    fn ensure_host_send(&mut self, id: &MessageId, rec: &OutgoingRecord, epoch: AccountEpoch) -> AccountEpoch {
        let bound = rec.submission.model.as_ref().map(|m| (m, rec.submission.variant.as_ref()));
        let asked = ChatChoice::for_chat(None, bound, rec.key.session.is_some(), None);
        self.host_sends.entry(id.clone()).or_insert_with(|| HostSend::new(epoch, asked)).epoch
    }

    pub(in crate::application) fn models_changed(&mut self) {
        self.host_sends.values_mut().for_each(|hs| hs.is_answered = false);
    }
}

impl HostCore {
    pub(in crate::application) fn record_has_to_follow(&self, sub: &PromptSubmissionSnapshot) -> bool {
        let before = sub.session_id.as_ref().and_then(|chat| self.conversation.snapshot().call_in(chat));
        before.is_some() || may_call(sub) && self.kernel.lanes.free_command().is_none()
    }

    pub(super) fn follow_started_chats(&mut self) {
        for started in self.conversation.session.take_started_chats() {
            self.kernel.redraw();
            self.conversation.session.follow_started_outgoing(&started);
            let StartedChat { slot, session } = started;
            self.chat_is_in(slot.window, &session);
            self.own::<ConversationScope>().chat_became(slot.clone(), session.clone());
            if self.draft_key(slot.window).as_ref() == Some(&slot) {
                self.chat_becomes(slot.window, Some(session));
            }
        }
    }

    pub(in crate::application) fn leave_started_chat(&mut self, window: WindowId, workspace: WorkspaceId) {
        let slot = DraftKey { window, workspace, session: None };
        if let Some(session) = self.conversation.session.leave_here_or_unanswered(&slot) {
            self.chat_is_in(window, &session);
            self.own::<ConversationScope>().chat_became(slot, session);
        }
    }

    pub(in crate::application) fn tell_of_send(&mut self, key: DraftKey, error: HostError) {
        let win = (self.draft_key(key.window).as_ref() == Some(&key)).then_some(key.window).or_else(|| {
            let s = key.session.as_ref()?;
            self.windows.ids().into_iter().find(|w| self.chat_session(*w).as_ref() == Some(s))
        });
        if let Some(w) = win {
            self.windows.tell(w, error);
        } else {
            self.own::<ConversationScope>().say_unsent(key, Some(Unsent::Refused(error)));
        }
    }

    pub(in crate::application) fn move_new_chat(&mut self, window: WindowId, workspace: &WorkspaceId) {
        if let Some(from) = self.draft_key(window).filter(|f| f.session.is_none() && &f.workspace != workspace) {
            let to = DraftKey { workspace: workspace.clone(), ..from.clone() };
            self.conversation.session.apply(codepuppy_session::Command::NewChatMoved { from, to }).ok();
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
        self.follow_waiting_sends();
        let shown = self.models.resolved_for(&self.chat_choice(&key, &self.settings.shared_snapshot()));
        let shown = shown.executable_target.map(|model| ModelPick { model, variant: shown.variant });
        let lifted =
            aside.map(|item| self.conversation.session.lift(&key, item, shown).ok_or(HostError::NoChatSession));
        let lifted = lifted.transpose()?;
        let sent = self.send_composed(key, dir, how);
        lifted.into_iter().for_each(|lifted| self.conversation.session.lower(lifted));
        self.follow_waiting_sends();
        sent
    }

    fn send_composed(&mut self, key: DraftKey, dir: CanonicalDirectory, how: PromptDelivery) -> Result<(), HostError> {
        self.draft_passes(&key)?;
        let (words, asked) = (self.draft_words(&key), self.chat_choice(&key, &self.settings.shared_snapshot()));
        if words.trim().is_empty() || self.may_begin() == Err(NotNow::Ending) {
            return Ok(());
        }
        let ((model, variant), verdict) = self.message_model(&key, &asked, None);
        let decided = match verdict {
            Some(Ok(())) => true,
            Some(Err(r)) if !(an_engine_may_help(r) && self.server.engine().is_some()) => {
                self.own::<ConversationScope>().say_unsent(key, Some(Unsent::Stopped(SendNotice::Blocked(r))));
                return Ok(());
            }
            None | Some(Err(_)) => false,
        };
        let choice = (model, variant, decided);
        if choice.2
            && self.server.live().is_some_and(|e| !e.fence_taken_back)
            && codepuppy_session::slash_call(&words).is_none()
        {
            self.kernel.lanes.prompt.has_room()?;
        }
        self.conversation.unsent_read(&key);
        let outdated = self.outdated_lines(&key);
        let id = self.conversation.session.prepare_outgoing_submission(
            &key,
            choice,
            dir,
            how,
            &*self.kernel.ids,
            &outdated,
        )?;
        self.conversation.host_sends.insert(id, HostSend::new(self.account.epoch(), asked));
        Ok(())
    }

    fn message_model(
        &self,
        key: &DraftKey,
        asked: &ChatChoice,
        decided: Option<(&EngineModelRef, Option<&ReasoningVariantId>)>,
    ) -> (MessageModel, Option<Result<(), SendBlockReason>>) {
        let mut asked = asked.clone();
        let mut history_due = false;
        if let (None, Some(SessionBinding::Unknown), Some(session)) = (&asked.explicit, &asked.session, &key.session) {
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
        let decided = rec
            .submission
            .model
            .as_ref()
            .filter(|_| rec.is_model_decided())
            .map(|m| (m, rec.submission.variant.as_ref()));
        let (_, Some(Err(r))) = self.message_model(&rec.key, &asked, decided) else { return false };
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

    pub(in crate::application) fn look_for_lost(&mut self) {
        let Some(prompts) = self.server.prompts().cloned() else { return };
        for id in self.conversation.session.take_lost() {
            let snapshot = self.conversation.snapshot();
            if let Some(r) = snapshot.submissions.get(&id) {
                self.submit(probe_job(Arc::clone(&prompts), (snapshot, r), None, false)).ok();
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
        self.mark(StartupMilestone::FirstMessageAdmitted);
        self.follow_started_chats();
    }

    fn way_out(&mut self, sub: &PromptSubmissionSnapshot) -> Result<(LaneName, Option<Receiver<()>>), HostError> {
        let Some(lane) = self.kernel.lanes.free_command().filter(|_| may_call(sub)) else {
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

    /// The user stops what goes on in the chat of `key`. Whether that took back a message that waited.
    pub(super) fn stop_sends_in(&mut self, key: &DraftKey) -> bool {
        let taken = self.conversation.session.stop_waiting_in(key);
        self.were_taken_back(&taken)
    }

    fn were_taken_back(&mut self, taken: &[(MessageId, WindowId)]) -> bool {
        let mut released = Vec::new();
        for (id, window) in taken {
            released.extend(self.conversation.host_sends.remove(id).and_then(|hs| hs.starting));
            self.windows.redraw(*window);
        }
        (!taken.is_empty()).then(|| self.follow_waiting_sends());
        released.into_iter().for_each(|s| release_starting(self.server.engine(), Some(s)));
        !taken.is_empty()
    }

    fn request_engine_for(
        &mut self,
        id: &MessageId,
        rec: &OutgoingRecord,
        demand: EngineDemand,
    ) -> Option<(Arc<LazyEngine>, HeldEngine)> {
        if self.conversation.is_starting() {
            return None;
        }
        let lazy = self.server.engine()?.clone();
        let owner = match (self.windows.contains_key(&rec.key.window), rec.submission.session_id.clone()) {
            (false, Some(id)) => LeaseOwner::Session { id },
            _ => LeaseOwner::Window { id: rec.key.window },
        };
        match lazy.request(owner, demand) {
            Ok(EngineAnswer::Ready(held)) => Some((lazy, held)),
            Ok(EngineAnswer::Starting(s)) => {
                if let Some(hs) = self.conversation.host_sends.get_mut(id) {
                    hs.starting = Some(s);
                }
                None
            }
            Err(err) => {
                self.fail_waiting_here(&err);
                None
            }
        }
    }

    /// The engine `id` asked for runs, and is let go of again: a message holds one only as it is handed over, or what
    /// keeps it here would keep the engine from making room for the next one. Returns whether that engine may have it.
    fn engine_runs_for(&mut self, id: &MessageId, lazy: &LazyEngine, held: HeldEngine) -> bool {
        let may_have_it = !lazy.keeps_out_of_the_fence_of(held.ports().generation);
        lazy.give_back(held);
        if let Some(hs) = self.conversation.host_sends.get_mut(id) {
            (hs.starting, hs.is_answered) = (None, true);
        }
        self.take_over_engine();
        may_have_it
    }

    fn settle_engine_poll(&mut self, id: &MessageId, poll: EnginePoll, lazy: &LazyEngine) {
        match poll {
            EnginePoll::Starting => {}
            EnginePoll::Ready(held) => _ = self.engine_runs_for(id, lazy, held),
            EnginePoll::Failed(err) => self.fail_waiting_here(&err),
        }
    }

    /// Has every message that is on its way take its next step. A loss of the engine is heard of first: after it
    /// nothing goes out that the user does not send.
    pub(in crate::application) fn follow_waiting_sends(&mut self) {
        if let Some(lost) = self.server.take_loss() {
            self.conversation.session.engine_lost(lost);
        }
        if self.may_begin().is_err() {
            return;
        }
        let ids: Vec<MessageId> = self.conversation.host_sends.keys().cloned().collect();
        let lazy = self.server.engine().cloned();
        for id in ids {
            if !self.conversation.snapshot().outgoing.contains_key(&id) {
                self.cancel_starting(&id);
            } else {
                if let Some((l, poll)) = lazy
                    .as_ref()
                    .zip(self.conversation.host_sends.get(&id).and_then(|h| h.starting.as_ref()))
                    .map(|(l, s)| (l, l.poll(s)))
                {
                    self.settle_engine_poll(&id, poll, l);
                }
                if self.conversation.host_sends.get(&id).is_some_and(HostSend::waits_for_engine)
                    && let Some(rec) = self.conversation.snapshot().outgoing.get(&id).cloned()
                {
                    self.refuse_unsendable_here(&id, &rec);
                }
            }
        }
        if self.conversation.snapshot().outgoing.is_empty() {
            return;
        }
        for _ in 0..3 {
            let (now_ms, cur) = (self.kernel.clock.monotonic().nanos() / 1_000_000, self.server.live());
            if let Some(e) = cur.filter(|_| self.server.engine().is_some()) {
                self.conversation.session.note_retiring_fence(e.generation, e.fence_taken_back);
            }
            let steps = {
                let (snap, s_gen, l) = (self.conversation.snapshot(), self.server.generation(), self.server.engine());
                let (has_l, down, dir) =
                    (l.is_some(), l.is_some_and(|e| e.stays_down()), self.server.prompts().is_some());
                let presence =
                    |g| EnginePresence::classify(cur, snap.retiring_fences_set(), s_gen, has_l, down, dir, g);
                let starting = self.conversation.is_starting();
                let blocked = |_: &MessageId, r: &OutgoingRecord| starting || self.record_has_to_follow(&r.submission);
                let w = OutgoingWorld {
                    now_ms,
                    current_engine: cur,
                    retiring_fences: snap.retiring_fences_set(),
                    engine_of: &presence,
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
        id: &MessageId,
        now_ms: u64,
        lost: StepOutcome,
        work: impl FnOnce() -> StepOutcome + Send + 'static,
    ) {
        // The step ends in any case. What is heard once another account is there says nothing of its messages.
        let unheard = lost.clone();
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
            self.conversation.session.outgoing_step_not_begun(id, now_ms);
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
                    // The disk has it as it is. Else the write says itself how it ended.
                    Ok((write, _)) => write.is_none(),
                    Err(()) => {
                        self.conversation.session.outgoing_step_not_begun(id, now_ms);
                        false
                    }
                };
                is_there.then(|| self.conversation.session.settle_outgoing_save(id, *for_engine, true, now_ms));
                is_there
            }
            OutgoingStep::Send { id, engine } => self.execute_outgoing_send(id, *engine, now_ms),
            OutgoingStep::Withdraw { id, engine, session, item } => {
                let (g, ctl) = (*engine, EngineControl::CancelQueued { session: session.clone(), item: item.clone() });
                let Some(l) = self.server.engine().cloned() else {
                    let res = self.server.control().map_or(Err(ControlFailure::EngineOffline), |c| c.control(&ctl));
                    self.conversation.session.settle_outgoing_withdraw(id, g, res);
                    return true;
                };
                let (i1, i2) = (id.clone(), id.clone());
                self.run_step_job(LaneName::Control, id, now_ms, StepOutcome::lost_withdraw(i1, g), move || {
                    StepOutcome::Withdrawn { id: i2, engine: g, result: l.control_on(g, &ctl) }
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
                    let rev = self.conversation.snapshot().is_fence_retiring(g);
                    self.conversation.session.settle_outgoing_ask(id, g, out, rev, now_ms);
                    return true;
                };
                let (i1, i2) = (id.clone(), id.clone());
                self.run_step_job(LaneName::Prompt, id, now_ms, StepOutcome::lost_ask(i1, g), move || {
                    let probe = l.probe_on(g, &asked);
                    let rev = l.running_generation() == Some(g) && l.keeps_out_of_the_fence_of(g);
                    StepOutcome::Asked { id: i2, engine: g, probe, fence_revoked: rev }
                });
                false
            }
        }
    }

    fn verify_outgoing_model(&mut self, id: &MessageId, rec: &OutgoingRecord, ans: bool) -> Option<bool> {
        let asked = self.conversation.host_sends.get(id).map(|h| h.asked.clone()).unwrap_or_default();
        let nothing = submission_words(&rec.submission).trim().is_empty() || self.may_begin() == Err(NotNow::Ending);
        let decided = rec
            .submission
            .model
            .as_ref()
            .filter(|_| rec.is_model_decided())
            .map(|m| (m, rec.submission.variant.as_ref()));
        let ((model, variant), verdict) = self.message_model(&rec.key, &asked, decided);
        let (r, b) = match verdict.filter(|_| !nothing) {
            Some(Ok(())) => (Some((model, variant)), None),
            Some(Err(r)) => (None, Some(r)),
            None => (None, None),
        };
        match rec.evaluate_send_check(r, b, nothing, ans, self.server.engine().is_some()) {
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
        let epoch = self.conversation.ensure_host_send(id, &rec, self.account.epoch());
        if !self.account.is_still(epoch) {
            self.come_back_outgoing(id, Some(SendNotice::EngineOffline));
            return false;
        }
        if rec.is_from_restart() {
            if self.server.engine().is_some() {
                self.chat_waits_for_engine(rec.submission.session_id.clone());
            } else if self.server.prompts().is_none() {
                self.come_back_outgoing(id, None);
            }
            return false;
        }
        let probing_gone_there = matches!(rec.place, OutgoingPlace::There { engine } if self.server.generation() > engine || self.server.engine().is_some_and(|e| e.stays_down()))
            && matches!(rec.wish, OutgoingWish::None | OutgoingWish::Now);
        if probing_gone_there {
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
        let Some((lazy, held)) = self.request_engine_for(id, &rec, demand) else { return false };
        let may_have_it = self.engine_runs_for(id, &lazy, held);
        if rec.is_model_decided() { may_have_it } else { self.verify_outgoing_model(id, &rec, true).is_some() }
    }

    /// Hands `id` over to the engine of `target_gen`, which it holds from here on. Returns whether its next step is
    /// another one by now.
    fn execute_outgoing_send(&mut self, id: &MessageId, target_gen: EngineGeneration, now_ms: u64) -> bool {
        let Some(rec) = self.conversation.snapshot().outgoing.get(id).cloned() else { return false };
        self.conversation.ensure_host_send(id, &rec, self.account.epoch());
        let asked_in = self.windows.contains_key(&rec.key.window).then_some(rec.key.window);
        if self.refuse_unsendable_here(id, &rec) {
            return false;
        }
        let call: SendCall = if let Some(lazy) = self.server.engine().cloned() {
            let Some((_, held)) = self.request_engine_for(id, &rec, EngineDemand::user(CONVERSATION_SEND)) else {
                return false;
            };
            let hold = EngineHold::new(Arc::clone(&lazy), held);
            if hold.generation() != Some(target_gen) {
                drop(hold);
                self.take_over_engine();
                self.conversation.session.begin_outgoing_step(&OutgoingStep::ResetToHere { id: id.clone() });
                return true;
            }
            self.take_over_engine();
            match self.verify_outgoing_model(id, &rec, true) {
                None => return false,
                // It goes out as another one than the disk has.
                Some(true) => return true,
                Some(false) => {}
            }
            Box::new(move |sub, looked| hold.send(sub, looked))
        } else {
            let Some(prompts) = self.server.prompts().cloned() else {
                self.come_back_outgoing(id, Some(SendNotice::EngineOffline));
                return false;
            };
            Box::new(move |sub, looked| codepuppy_session::send_prepared(prompts.as_ref(), sub, looked))
        };
        self.conversation.session.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: target_gen });
        let Ok((lane, turn)) = self.way_out(&rec.submission) else {
            self.conversation.session.outgoing_step_not_begun(id, now_ms);
            return false;
        };
        let Some(sent) = self.conversation.snapshot().prepared(id) else { return false };
        let (prompts, check) = (self.server.prompts().cloned(), self.file_check());
        let job = send_job(lane, SendCtx(asked_in, Some(target_gen)), id.clone(), move || {
            turn.into_iter().for_each(|t| _ = t.recv());
            match (check.holds_back(sent.submission()), &prompts) {
                (Some(why), _) => PromptReceipt::held_back(why),
                (None, Some(p)) => codepuppy_session::send_what_did_not_arrive(p.as_ref(), &sent, call),
                (None, None) => PromptReceipt::unanswered(),
            }
        });
        let Ok(_) = self.submit(job) else {
            self.conversation.session.outgoing_step_not_begun(id, now_ms);
            return false;
        };
        self.kernel.redraw();
        self.drain_checkpoint_notices();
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
        admission: codepuppy_contracts::session::PromptAdmission,
    ) {
        let (_, done) = self.with_own::<ConversationScope, _>(|own, effects| {
            let sent_in = SendCtx(Some(window), None);
            own.prompt_ended(sent_in, message, PromptReceipt::from(admission), Standing::Current, effects);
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
