//! How the host uses an engine that starts on demand (ADR-059, design §4.9 RT-04).
//!
//! A prompt is prepared first and the engine asked for without waiting. While it starts nothing is
//! recorded: the draft stays as it is, and an engine that does not come up leaves a prompt that was
//! never sent, which the window says. Once it runs, the prompt goes the way every prompt goes.

use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use codepuppy_session::timeline::TimelineEvent;
use codepuppy_session::{Draft, PreparedPrompt};

use super::*;
use crate::composition::engine::{EngineAnswer, EngineDemand, EngineHold, EnginePoll, StartingEngine};
use crate::runtime::AcquireError;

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

impl HostCore {
    /// Whether the draft of `key` is already waiting for the engine. A draft changed since then is
    /// sent after the one that waits.
    pub(super) fn is_waiting_to_send(&mut self, key: &DraftKey, delivery: PromptDelivery) -> bool {
        let draft = self.conversation.session.snapshot().drafts.get(key);
        let Some(waiting) = self.conversation.starting.iter_mut().find(|send| &send.key == key) else { return false };
        if waiting.draft.as_ref() != draft {
            waiting.again = Some(delivery);
        }
        true
    }

    /// The first prompt of the new chat of `slot`, if it waits for the engine, goes on waiting as the
    /// prompt of the session it starts.
    pub(super) fn leave_waiting_send(&mut self, slot: &DraftKey) {
        if let Some(waiting) = self.conversation.starting.iter_mut().find(|send| &send.key == slot) {
            self.conversation.session.leave_unsent_chat(&mut waiting.prepared);
            waiting.key.clone_from(waiting.prepared.key());
        }
    }

    /// Sends `prepared` on the engine, which starts if it does not run. Returns at once.
    pub(super) fn send_on_demand(
        &mut self,
        engine: Arc<LazyEngine>,
        window: WindowId,
        key: DraftKey,
        directory: CanonicalDirectory,
        prepared: PreparedPrompt,
    ) -> Result<(), HostError> {
        let demand = EngineDemand::user("conversation.send");
        match engine.request(LeaseOwner::Window { id: window }, demand) {
            Ok(EngineAnswer::Ready(held)) => self.begin_send(EngineHold::new(engine, held), window, key, prepared),
            Ok(EngineAnswer::Starting(starting)) => {
                let draft = self.conversation.session.snapshot().drafts.get(&key).cloned();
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
    fn begin_send(
        &mut self,
        engine: EngineHold,
        window: WindowId,
        key: DraftKey,
        prepared: PreparedPrompt,
    ) -> Result<(), HostError> {
        self.take_over_engine();
        self.capabilities_for_send(window);
        let submission = prepared.submission().clone();
        let message_id = submission.message_id.clone();
        let job = HostJob::Prompt { key: key.clone(), message_id: message_id.clone() };
        self.submit_job(Some(window), job, move || HostOutcome::Prompt {
            key,
            message_id,
            receipt: engine.send(&submission),
        })?;
        self.conversation.session.begin_prompt_submission(prepared);
        Ok(())
    }

    /// The engine did not come up: nothing was sent and the draft is as it was.
    fn not_sent(&mut self, window: WindowId, _error: &AcquireError) {
        self.kernel.generation += 1;
        if let Some(state) = self.windows.get_mut(&window) {
            state.transient = Some(SendNotice::EngineOffline);
        }
    }

    /// Settles one waiting prompt by how its request for the engine ended.
    fn engine_answered(&mut self, engine: &Arc<LazyEngine>, send: StartingSend, answer: EnginePoll) {
        let StartingSend { starting, window, key, directory, prepared, draft, again } = send;
        self.kernel.generation += 1;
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
        let mut sent = self.begin_send(hold, window, key.clone(), prepared);
        if let (Ok(()), Some(delivery)) = (&sent, again) {
            sent = self.submit_prompt(window, key, directory, delivery);
        }
        if let (Err(error), Some(state)) = (sent, self.windows.get_mut(&window)) {
            state.job_error = Some(error);
        }
    }

    /// Follows the engine without waiting: the milestones it reached join the timeline, prompts it
    /// became ready for go out, a new generation is taken over with what it registered, what it
    /// reported is applied, and what is idle for long enough is stopped. Returns whether anything
    /// shown changed.
    pub(super) fn follow_engine(&mut self) -> bool {
        let Some(engine) = self.server.engine.clone() else { return false };
        engine.registry().tick();
        let before = self.kernel.generation;
        for (milestone, at) in self.kernel.diagnostics.milestones() {
            // One the timeline has already stays as it is.
            self.kernel.timeline.mark(milestone, at, None).ok();
        }
        for send in std::mem::take(&mut self.conversation.starting) {
            match engine.poll(&send.starting) {
                EnginePoll::Starting => self.conversation.starting.push(send),
                answer => self.engine_answered(&engine, send, answer),
            }
        }
        self.take_over_engine();
        self.follow_events(&engine);
        self.report_viewed_folders(&engine);
        self.kernel.generation != before
    }

    /// Takes over the generation of the engine that runs now, once, with what it registered.
    fn take_over_engine(&mut self) {
        let running = self.server.engine.as_ref().and_then(|engine| engine.running_generation());
        if running == self.server.registered {
            return;
        }
        self.server.registered = running;
        if let Some(generation) = running {
            self.kernel.generation += 1;
            self.server.news.engine_replaced();
            self.advance_engine_generation(generation);
            self.extensions.registrations += 1;
            // A failed read leaves the facts unknown, which the snapshot says.
            self.models.service.refresh().ok();
            self.list_chats_of_windows();
            self.workspace.service.views_unknown();
        }
    }

    /// Waits for the engine on behalf of every waiting prompt and sends it. Off the frame only.
    pub(super) fn finish_starting_sends(&mut self) {
        let Some(engine) = self.server.engine.clone() else { return };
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

    /// Starts the engine to learn which models it offers, when no run of it ever said. Its answer
    /// arrives with [`Self::follow_engine`].
    pub(super) fn discover_models(&mut self) {
        // What the last run registered may still be on its way from the disk.
        if !self.models_unknown() || self.start.waits_for_models() {
            return;
        }
        let Some(engine) = self.server.engine.as_ref() else { return };
        let demand = EngineDemand {
            purpose: EnginePurpose::Interactive,
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::CapabilityDiscovery,
            subject: "models.discover",
        };
        // Without an engine the page keeps saying that no model is known.
        engine.prewarm(demand).ok();
    }

    /// Whether an engine runs that a control could reach.
    pub(super) fn engine_reachable(&self) -> bool {
        match &self.server.engine {
            Some(engine) => engine.is_running(EnginePurpose::Interactive),
            None => self.server.engine_control.is_some(),
        }
    }

    /// Keeps the engine that reported `turn` for as long as that turn of `session` runs on it.
    pub(super) fn follow_turn(&self, session: &SessionId, turn: TurnChange) {
        let Some(engine) = &self.server.engine else { return };
        match turn {
            TurnChange::Started(generation) => {
                engine.turn_started_in(session, generation);
            }
            TurnChange::Ended(generation) => engine.turn_ended_in(session, generation),
        }
    }
}

/// What an engine event says about the turn of its session, with the generation that said it.
#[derive(Clone, Copy)]
pub(super) enum TurnChange {
    Started(EngineGeneration),
    Ended(EngineGeneration),
}

impl TurnChange {
    pub(super) const fn of(event: &LiveEvent) -> Option<Self> {
        match event.event {
            TimelineEvent::ExecutionStarted { .. } => Some(Self::Started(event.generation)),
            TimelineEvent::ExecutionIdle | TimelineEvent::ExecutionInterrupted => Some(Self::Ended(event.generation)),
            _ => None,
        }
    }
}
