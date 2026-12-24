//! The way of a prompt from its draft to the engine and back (ADR-059, design §4.9 RT-04).
//!
//! A prompt is prepared first and the engine asked for without waiting. While it starts nothing is
//! recorded: the draft stays as it is, and an engine that does not come up leaves a prompt that was
//! never sent, which the window says. Once it runs, the prompt goes the way every prompt goes.
//!
//! What was sent is settled by its message id, under the account it was sent for, whichever engine runs by
//! then. A prompt nobody heard of is looked for and never sent again.

use codepuppy_contracts::models::{PreflightBlockReason, SendBlockReason};
use codepuppy_session::{Draft, PreparedPrompt, StartedChat};

use super::*;
use crate::composition::engine::{EngineAnswer, EnginePoll, StartingEngine};
use crate::runtime::AcquireError;

/// A send pressed before it was known which models there are.
pub(super) struct HeldSend {
    window: WindowId,
    key: DraftKey,
    directory: CanonicalDirectory,
    delivery: PromptDelivery,
}

/// A prompt that waits for the engine to start.
pub(super) struct StartingSend {
    starting: StartingEngine,
    window: WindowId,
    key: DraftKey,
    directory: CanonicalDirectory,
    prepared: PreparedPrompt,
    /// The draft it was prepared from.
    draft: Option<Draft>,
    /// Send was pressed again on another draft: that one follows this prompt.
    again: Option<PromptDelivery>,
}

impl Own<'_, ConversationScope> {
    /// Settles the prompt `message_id` by what its send came back with. The answer counts for the
    /// account it was sent under, whichever engine generation runs now. After an account change only
    /// a definite refusal is taken as it is; anything else leaves the outcome open for the read-only
    /// check, and nothing is sent again.
    fn prompt_ended(
        &mut self,
        window: WindowId,
        message_id: &MessageId,
        receipt: PromptReceipt,
        standing: Standing,
        effects: &mut Effects,
    ) {
        let taken = standing.is_current() || receipt.definitely_refused();
        let receipt = if taken { receipt } else { PromptReceipt::unanswered() };
        // A submission the session domain no longer holds went with a data clear.
        let Ok(outcome) = self.session.settle_prompt_submission(message_id, receipt) else { return };
        match outcome {
            SubmitOutcome::Admitted { .. } => effects.look_again(ConversationEffect::Admitted),
            SubmitOutcome::Rejected { error, .. } => {
                // The draft it left from has been replaced, so no page still holds this refusal.
                if !self.session.snapshot().submissions.contains_key(message_id) {
                    effects.raise(HostEffect::Tell { window, error: HostError::PromptRefused(error) });
                }
            }
            SubmitOutcome::Unconfirmed { .. } => {
                if !self.is_open(window) {
                    effects.look_again(ConversationEffect::GiveUp(window));
                }
            }
        }
    }
}

/// The send of the prompt `message_id` from `window`, for the prompt lane. One whose worker ended may have
/// reached the engine: the composer offers the read-only check.
fn send_job(
    window: WindowId,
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
    let send = Job::on(LaneName::Prompt, send).asked_in(window).within(&[Scope::Account]).lost_untold();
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
        for StartedChat { slot, session } in self.conversation.session.take_started_chats() {
            self.kernel.redraw();
            if self.draft_key(slot.window).as_ref() == Some(&slot)
                && let Some(chat) = self.windows.get_mut(&slot.window).and_then(|state| state.chat.as_mut())
            {
                chat.session = Some(session);
            }
        }
    }

    /// `window` begins another new chat in `workspace`. One it started there before that has no answer yet,
    /// or waits for the engine to start, leaves the slot to it.
    pub(in crate::application) fn leave_started_chat(&mut self, window: WindowId, workspace: WorkspaceId) {
        let slot = DraftKey { window, workspace, session: None };
        self.leave_waiting_send(&slot);
        self.conversation.session.leave_unanswered_chat(&slot);
    }

    /// Sends the draft of `key` on the model its chat is on, which its page shows. What stops it is decided here and
    /// nothing is queued then; the engine itself is called on the prompt lane, once. The draft stays
    /// until the engine admitted it, so a full or stopped lane loses nothing.
    pub(in crate::application) fn submit_prompt(
        &mut self,
        window: WindowId,
        key: DraftKey,
        directory: CanonicalDirectory,
        delivery: PromptDelivery,
    ) -> Result<(), HostError> {
        self.draft_passes(&key)?;
        if !self.models.is_known() {
            // A second press on the same draft is the same send.
            self.conversation.held.retain(|held| held.key != key);
            self.conversation.held.push(HeldSend { window, key, directory, delivery });
            return Ok(());
        }
        let models = self.models.resolved_for(&self.chat_choice(&key));
        let draft = models_binding::draft_text(self.conversation.snapshot(), &key);
        let checked = models_binding::check_send(&models, draft);
        let stopped = match (&checked, self.server.prompts()) {
            (SendCheck::Nothing, _) => return Ok(()),
            (SendCheck::Blocked(reason), _) => Some(SendNotice::Blocked(*reason)),
            (SendCheck::Ready { .. }, None) => Some(SendNotice::EngineOffline),
            (SendCheck::Ready { .. }, Some(_)) => None,
        };
        self.own::<ConversationScope>().say_unsent(window, stopped);
        let (SendCheck::Ready { model, variant }, Some(prompts)) = (checked, self.server.prompts().cloned()) else {
            if stopped == Some(SendNotice::Blocked(SendBlockReason::Preflight(PreflightBlockReason::ByokNotRegistered)))
            {
                self.register_own_models(window);
            }
            self.discover_models();
            return Ok(());
        };
        self.conversation.session.apply(codepuppy_session::Command::SetDraftModel {
            key: key.clone(),
            model,
            variant,
        })?;
        if self.is_waiting_to_send(&key, delivery) {
            return Ok(());
        }
        let origin = PromptOrigin::for_followup(delivery);
        let prepared = self.conversation.session.prepare_prompt_submission(
            &key,
            directory.clone(),
            origin,
            self.kernel.ids.as_ref(),
        );
        let prepared = match prepared {
            Ok(prepared) => prepared,
            // Pressed again while this very prompt is on its way.
            Err(SessionError::SubmissionInFlight) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        if let Some(engine) = self.server.engine().cloned() {
            self.retire_outdated_engine();
            return self.send_on_demand(engine, window, key, directory, prepared);
        }
        self.capabilities_for_send(window);
        let submission = prepared.submission().clone();
        let message_id = submission.message_id.clone();
        self.submit(send_job(window, message_id, move || {
            codepuppy_session::send_prepared(prompts.as_ref(), &submission)
        }))?;
        self.conversation.session.begin_prompt_submission(prepared);
        Ok(())
    }

    /// Checks the last submission of `key` read-only, on the prompt lane. Never resends.
    pub(in crate::application) fn submit_reconcile(
        &mut self,
        window: WindowId,
        key: DraftKey,
    ) -> Result<(), HostError> {
        let Some(prompts) = self.server.prompts().cloned() else { return Ok(()) };
        let Some(record) = self.conversation.snapshot().latest_submission(&key) else { return Ok(()) };
        let submission = record.submission.clone();
        let message_id = submission.message_id.clone();
        // A check whose worker ended first leaves the prompt as unconfirmed as before; it can be
        // checked again.
        let check = move || -> Settle<ConversationScope> {
            let outcome = codepuppy_session::probe_submission(prompts.as_ref(), &submission);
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

    /// Whether the draft of `key` is already waiting for the engine. A draft changed since then is
    /// sent after the one that waits.
    fn is_waiting_to_send(&mut self, key: &DraftKey, delivery: PromptDelivery) -> bool {
        let ConversationScope { session, starting, .. } = &mut self.conversation;
        let draft = session.snapshot().drafts.get(key);
        let Some(waiting) = starting.iter_mut().find(|send| &send.key == key) else { return false };
        if waiting.draft.as_ref() != draft {
            waiting.again = Some(delivery);
        }
        true
    }

    /// The first prompt of the new chat of `slot`, if it waits for the engine, goes on waiting as the
    /// prompt of the session it starts.
    fn leave_waiting_send(&mut self, slot: &DraftKey) {
        if let Some(waiting) = self.conversation.starting.iter_mut().find(|send| &send.key == slot) {
            self.conversation.session.leave_unsent_chat(&mut waiting.prepared);
            waiting.key.clone_from(waiting.prepared.key());
        }
    }

    /// Sends `prepared` on the engine, which starts if it does not run. Returns at once.
    fn send_on_demand(
        &mut self,
        engine: Arc<LazyEngine>,
        window: WindowId,
        key: DraftKey,
        directory: CanonicalDirectory,
        prepared: PreparedPrompt,
    ) -> Result<(), HostError> {
        let demand = EngineDemand::user("conversation.send");
        match engine.request(LeaseOwner::Window { id: window }, demand) {
            Ok(EngineAnswer::Ready(held)) => self.begin_send(EngineHold::new(engine, held), window, prepared),
            Ok(EngineAnswer::Starting(starting)) => {
                let draft = self.conversation.snapshot().drafts.get(&key).cloned();
                self.conversation.starting.push(StartingSend {
                    starting,
                    window,
                    key,
                    directory,
                    prepared,
                    draft,
                    again: None,
                });
                Ok(())
            }
            Err(error) => {
                self.not_sent(window, &error);
                Ok(())
            }
        }
    }

    /// Hands `prepared` to the prompt lane with the engine it goes to. The turn's capability snapshot
    /// is taken here, under the generation of that engine and not of the one before it.
    fn begin_send(&mut self, engine: EngineHold, window: WindowId, prepared: PreparedPrompt) -> Result<(), HostError> {
        self.take_over_engine();
        self.capabilities_for_send(window);
        let submission = prepared.submission().clone();
        let message_id = submission.message_id.clone();
        self.submit(send_job(window, message_id, move || engine.send(&submission)))?;
        self.conversation.session.begin_prompt_submission(prepared);
        Ok(())
    }

    /// The engine did not come up: nothing was sent and the draft is as it was.
    fn not_sent(&mut self, window: WindowId, error: &AcquireError) {
        self.kernel.redraw();
        self.own::<ConversationScope>().say_unsent(window, Some(engine_notice(error)));
    }

    /// Settles one waiting prompt by how its request for the engine ended.
    fn engine_answered(&mut self, engine: &Arc<LazyEngine>, send: StartingSend, answer: EnginePoll) {
        let StartingSend { starting, window, key, directory, prepared, draft, again } = send;
        self.kernel.redraw();
        let held = match answer {
            EnginePoll::Ready(held) => held,
            EnginePoll::Failed(error) => return self.not_sent(window, &error),
            EnginePoll::Starting => {
                self.conversation.starting.push(StartingSend {
                    starting,
                    window,
                    key,
                    directory,
                    prepared,
                    draft,
                    again,
                });
                return;
            }
        };
        let hold = EngineHold::new(Arc::clone(engine), held);
        let mut sent = self.begin_send(hold, window, prepared);
        if let (Ok(()), Some(delivery)) = (&sent, again) {
            sent = self.submit_prompt(window, key, directory, delivery);
        }
        if let Err(error) = sent {
            self.windows.tell(window, error);
        }
    }

    /// Sends what waited until it was known which models there are.
    pub(in crate::application) fn send_held(&mut self) {
        for HeldSend { window, key, directory, delivery } in std::mem::take(&mut self.conversation.held) {
            if let Err(error) = self.submit_prompt(window, key, directory, delivery) {
                self.windows.tell(window, error);
            }
        }
    }

    /// Sends the prompts whose engine answered; the others go on waiting.
    pub(in crate::application) fn follow_starting_sends(&mut self, engine: &Arc<LazyEngine>) {
        for send in std::mem::take(&mut self.conversation.starting) {
            match engine.poll(&send.starting) {
                EnginePoll::Starting => self.conversation.starting.push(send),
                answer => self.engine_answered(engine, send, answer),
            }
        }
    }

    /// Waits for the engine on behalf of every waiting prompt and sends it. Off the frame only.
    pub(in crate::application) fn finish_starting_sends(&mut self) {
        let Some(engine) = self.server.engine().cloned() else { return };
        while !self.conversation.starting.is_empty() {
            let send = self.conversation.starting.remove(0);
            let answer = match engine.wait(&send.starting) {
                Ok(held) => EnginePoll::Ready(held),
                Err(error) => EnginePoll::Failed(error),
            };
            self.engine_answered(&engine, send, answer);
        }
        self.follow_engine();
    }
}

/// What the window says when no engine came up. One of before that is not known to have ended lets no
/// other start in this process, so asking again would not help.
fn engine_notice(error: &AcquireError) -> SendNotice {
    match error {
        AcquireError::Quarantined | AcquireError::StopTimedOut => SendNotice::EngineStuck,
        AcquireError::StartFailed(failure) if !failure.cleaned_up => SendNotice::EngineStuck,
        _ => SendNotice::EngineOffline,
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
            let receipt = PromptReceipt { admission, probed: None };
            own.prompt_ended(window, &message, receipt, Standing::Current, effects);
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
            (StartFailure::clean("engine-exited").into(), SendNotice::EngineOffline),
            (AcquireError::TimedOut, SendNotice::EngineOffline),
            (AcquireError::Invalidated, SendNotice::EngineOffline),
        ] {
            assert_eq!(engine_notice(&error), notice, "{error:?}");
        }
    }
}
