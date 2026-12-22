//! Conversation use cases: the timeline, stop and steer, engine events and attachments.

use codepuppy_session::timeline::ExecutionStatus;

use super::engine_use::TurnChange;
use super::*;

impl HostCore {
    /// Applies one event of the engine's live stream.
    pub(super) fn live_event(&mut self, session: SessionId, event: LiveEvent) -> LiveOutcome {
        self.generation += 1;
        let turn = TurnChange::of(&event);
        let outcome = self.session.apply_live_event(session.clone(), event);
        // Only what the timeline took is news: a repeated or late event says nothing about the turn
        // that runs now.
        if let (LiveOutcome::Applied, Some(turn)) = (outcome, turn) {
            self.follow_turn(&session, turn);
        }
        self.drain_session_effects();
        outcome
    }

    /// Merges the history the engine returned for `session`. The end or the start of a turn may be
    /// among what the stream missed, so the turn is taken from the merged timeline.
    pub(super) fn history_arrived(
        &mut self,
        session: SessionId,
        snapshot: HistorySnapshot,
    ) -> Result<MergeReport, HostError> {
        self.generation += 1;
        let generation = snapshot.generation;
        let report = self.session.apply_history(session.clone(), snapshot)?;
        let timeline = self.session.snapshot().timelines.get(&session);
        match timeline.map(SessionTimeline::status) {
            Some(ExecutionStatus::Running { .. }) => self.follow_turn(&session, TurnChange::Started(generation)),
            Some(ExecutionStatus::Idle) => self.follow_turn(&session, TurnChange::Ended(generation)),
            _ => {}
        }
        self.drain_session_effects();
        Ok(report)
    }

    /// Hands the session domain's pending work to the engine, in order, and keeps each outcome.
    pub(super) fn drain_session_effects(&mut self) {
        let effects = self.session.take_effects();
        for control in approval_desk::controls_of(effects) {
            // Each outcome is kept in the control log; a refused or unconfirmed control is
            // reconciled from the engine's own next snapshot, never retried blind.
            self.send_control(None, control).ok();
        }
    }

    /// Hands `control` to the engine and keeps its outcome. An engine that starts on demand is asked
    /// on the prompt lane, after the prompts before it; `window` is told when that fails.
    pub(super) fn send_control(
        &mut self,
        window: Option<WindowId>,
        control: EngineControl,
    ) -> Result<(), ControlFailure> {
        if let Some(engine) = self.server.engine.clone() {
            let asked = control.clone();
            let queued = self.submit_job(window, HostJob::Control(control.clone()), move || {
                let result = engine.control(&asked);
                HostOutcome::Control { control: asked, result }
            });
            // Nothing reached the engine.
            return queued.map_err(|_| {
                self.server.controls.push((control, Err(ControlFailure::EngineOffline)));
                ControlFailure::EngineOffline
            });
        }
        let result = match &self.server.engine_control {
            Some(engine) => engine.control(&control),
            None => Err(ControlFailure::EngineOffline),
        };
        self.server.controls.push((control, result));
        result
    }

    pub(super) fn conversation_props(&self, window: WindowId, state: &WindowState) -> feature_conversation::ViewProps {
        let key = self.draft_key(window);
        let session = state.chat.as_ref().and_then(|chat| chat.session.as_ref());
        let approval = session.and_then(|session| self.approvals.view.first_for(session));
        let snapshot = self.session.snapshot();
        let mut props = conversation_binding::props(snapshot, key.as_ref(), approval, state.preedit.clone(), false);
        // Where this window scrolled in this session: it outlives a switch to another page.
        if let Some(session) = session {
            let viewport = ViewportKey { window, session: session.clone() };
            props.anchor = conversation_binding::page_anchor(snapshot, session, &snapshot.scroll_anchor(&viewport));
        }
        props
    }
}

impl DesktopHost {
    /// A press on the conversation page.
    pub fn conversation_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let (scroll, action) = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let props = core.conversation_props(window, state);
            let scroll = feature_conversation::scroll_intent(&props, intent);
            (scroll, feature_conversation::intent_action(&props, intent))
        };
        if let Some(scroll) = scroll {
            return self.scroll_conversation(window, scroll);
        }
        match action {
            Some(action) => self.conversation_action(window, action),
            None => Ok(()),
        }
    }

    /// Moves `window`'s view of its chat's history. The position is kept for this window and
    /// session, so it outlives a switch to another page; [`TimelineScroll::Latest`] follows new
    /// messages again.
    pub fn scroll_conversation(&self, window: WindowId, scroll: TimelineScroll) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
        let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let page = core.conversation_props(window, state).scrolled(scroll);
        let anchor = conversation_binding::session_anchor(core.session.snapshot(), &session, page);
        let viewport = ViewportKey { window, session };
        core.session.apply(codepuppy_session::Command::SetScrollAnchor { viewport, anchor })?;
        core.generation += 1;
        Ok(())
    }

    /// Forwards a conversation page action. Drafts and sends go the same way as on the models
    /// page; stop and steer go through the session domain, whose effects reach the engine.
    pub fn conversation_action(&self, window: WindowId, action: ConversationAction) -> Result<(), HostError> {
        let models_action = match action {
            ConversationAction::EditDraft(text) => {
                let mut core = self.core.borrow_mut();
                let key = core.draft_key(window).ok_or(HostError::NoWorkspace)?;
                core.generation += 1;
                core.session.apply(codepuppy_session::Command::EditDraft { key, text })?;
                return Ok(());
            }
            ConversationAction::Send => ModelsAction::Send,
            ConversationAction::SendWith(delivery) => ModelsAction::SendWith(delivery),
            ConversationAction::ReconcileNow => ModelsAction::Reconcile,
            ConversationAction::Stop => {
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                if !core.engine_reachable() {
                    return Err(ControlFailure::EngineOffline.into());
                }
                core.mark(StartupMilestone::InputReady);
                core.generation += 1;
                core.session.apply(codepuppy_session::Command::RequestStop { session })?;
                core.drain_session_effects();
                return Ok(());
            }
            ConversationAction::SteerQueued(item) => {
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                if !core.engine_reachable() {
                    return Err(ControlFailure::EngineOffline.into());
                }
                core.generation += 1;
                core.session.apply(codepuppy_session::Command::RequestSteer { session, item })?;
                core.drain_session_effects();
                return Ok(());
            }
            ConversationAction::CancelQueued(item) => {
                // The engine owns the queue; its inbox event takes the item off the timeline.
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                core.generation += 1;
                core.send_control(Some(window), EngineControl::CancelQueued { session, item })?;
                return Ok(());
            }
            ConversationAction::OpenPreview(resource) => return self.open_preview(window, resource),
            // A press queues the decision; its policy rule, journal and reply are written off the
            // frame and the card leaves at once.
            ConversationAction::AnswerApproval(answer) => return self.submit_approval(window, answer),
        };
        self.models_action(window, models_action)
    }

    /// Engine controls sent so far, with their outcome, oldest first.
    pub fn engine_controls(&self) -> Vec<(EngineControl, Result<(), ControlFailure>)> {
        self.core.borrow().server.controls.clone()
    }

    /// Switches `window` to `session` in its current workspace (`None` is the new-chat slot).
    pub fn open_chat_session(&self, window: WindowId, session: Option<SessionId>) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        if !core.open_chat(window, None, session) {
            return Err(HostError::NoWorkspace);
        }
        core.generation += 1;
        Ok(())
    }

    /// One event of the engine's live stream for `session`.
    pub fn session_live_event(&self, session: SessionId, event: LiveEvent) -> LiveOutcome {
        self.core.borrow_mut().live_event(session, event)
    }

    /// The history snapshot the engine returned for `session` (after a reconnect, or on open).
    pub fn session_history(&self, session: SessionId, snapshot: HistorySnapshot) -> Result<MergeReport, HostError> {
        self.core.borrow_mut().history_arrived(session, snapshot)
    }

    /// The engine event stream dropped: every timeline waits for a history snapshot first.
    pub fn session_stream_disconnected(&self) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        // Marking the stream down cannot fail.
        core.session.apply(codepuppy_session::Command::StreamDisconnected).ok();
    }

    /// The event stream is back under `generation`.
    pub fn session_stream_reconnected(&self, generation: EngineGeneration) {
        let mut core = self.core.borrow_mut();
        if let Some(engine) = &core.server.engine {
            engine.generation_seen(generation);
        }
        core.advance_engine_generation(generation);
        core.generation += 1;
        core.session.apply(codepuppy_session::Command::StreamReconnected { generation }).ok();
    }

    /// The tool bindings the host verified; only these keep a first-party authority (#587).
    pub fn set_trusted_tool_bindings(&self, bindings: TrustedBindingSet) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        // Kept so a data clear's fresh session domain trusts the same bindings.
        core.trusted = Some(bindings.clone());
        core.session.apply(codepuppy_session::Command::SetTrustedToolBindings { bindings }).ok();
    }

    /// Attaches a file to `window`'s draft; an audio or video file with its digest starts its
    /// transcript at once (#233).
    pub fn attach_to_draft(
        &self,
        window: WindowId,
        attachment: AttachmentRef,
        content: Option<Sha256Digest>,
    ) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let key = core.draft_key(window).ok_or(HostError::NoWorkspace)?;
        core.generation += 1;
        core.session.apply(codepuppy_session::Command::AttachToDraft { key, attachment, content })?;
        core.drain_session_effects();
        Ok(())
    }

    /// Progress of a transcript the engine is producing.
    pub fn transcript_progress(&self, prefetch: PrefetchKey, state: TranscriptPrefetchState) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.session.apply(codepuppy_session::Command::TranscriptProgress { prefetch, state })?;
        Ok(())
    }
}
