//! Conversation use cases: the timeline, stop and steer, engine events and attachments.

use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::ElicitationRequestId;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::session::{ElicitationPrompt, ElicitationResolution};
use codepuppy_permissions::fingerprint::ApprovalAction;
use codepuppy_platform::fs_identity::{ContainmentError, directory_identity, resolve_contained_file};
use codepuppy_platform::release_manifest::observe_file;
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_session::{Elicitation, ElicitationEdit, ElicitationReply, ElicitationVerdict, classify_attachment};
use codepuppy_ui::Message;

use super::engine_use::TurnChange;
use super::*;
use crate::composition::engine::{EngineDemand, EngineHold};
use crate::shell::DropTarget;
use crate::windows::PageTextField;

/// The conversations: drafts, timelines and submissions keyed by window, workspace and session.
pub(super) struct ConversationScope {
    pub(super) session: SessionService,
    /// The tool bindings the host last verified; they outlive a data clear.
    pub(super) trusted: Option<TrustedBindingSet>,
    /// What the engine was asked about running turns, with what it answered.
    pub(super) controls: Vec<(EngineControl, Result<(), ControlFailure>)>,
    /// Prompts that wait for the engine to start, in the order they were sent.
    pub(super) starting: Vec<StartingSend>,
}

/// A file that was attached and is being read.
#[derive(Clone)]
struct ReadingFile {
    window: WindowId,
    key: DraftKey,
    url: String,
    /// The path for the field to show again when the file cannot be read; empty for none.
    typed: String,
    /// Attaching it put the file into the draft; it was not there before.
    added: bool,
}

/// Reads the file at `path`: a digest for an audio or video file, nothing more for any other file or
/// a folder. An error when there is nothing at `path` that can be read.
fn read_attachment(path: &Path, media: bool) -> Result<Option<Sha256Digest>, ContainmentError> {
    if directory_identity(path).is_ok() {
        return Ok(None);
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return Err(ContainmentError::Missing) };
    match resolve_contained_file(parent, Path::new(name)) {
        // A link to a file in another folder is that file.
        Ok(_) | Err(ContainmentError::Outside) => {}
        Err(error) => return Err(error),
    }
    if !media {
        return Ok(None);
    }
    Ok(Some(observe_file(path)?.digest))
}

impl HostCore {
    /// Applies one event of the engine's live stream.
    pub(super) fn live_event(&mut self, session: SessionId, event: LiveEvent) -> LiveOutcome {
        self.kernel.generation += 1;
        let turn = TurnChange::of(&event);
        let outcome = self.conversation.session.apply_live_event(session.clone(), event);
        // Only what the timeline took is news: a repeated or late event says nothing about the turn
        // that runs now.
        if let (LiveOutcome::Applied, Some(turn)) = (outcome, turn) {
            self.follow_turn(&session, turn);
            if matches!(turn, TurnChange::Ended(_)) {
                self.archive_turns(&session);
            }
        }
        // No press waits for these; the control log says what became of them.
        self.drain_session_effects(None).ok();
        outcome
    }

    /// Merges the history the engine returned for `session`. The end or the start of a turn may be
    /// among what the stream missed, so the turn is taken from the merged timeline.
    pub(super) fn history_arrived(
        &mut self,
        session: SessionId,
        snapshot: HistorySnapshot,
    ) -> Result<MergeReport, HostError> {
        self.kernel.generation += 1;
        let generation = snapshot.generation;
        let report = self.conversation.session.apply_history(session.clone(), snapshot)?;
        let timeline = self.conversation.session.snapshot().timelines.get(&session);
        match timeline.map(SessionTimeline::status) {
            Some(ExecutionStatus::Running { .. }) => self.follow_turn(&session, TurnChange::Started(generation)),
            Some(ExecutionStatus::Idle) => {
                self.follow_turn(&session, TurnChange::Ended(generation));
                self.archive_turns(&session);
            }
            _ => {}
        }
        self.drain_session_effects(None).ok();
        Ok(report)
    }

    /// Hands the session domain's pending work to the engine, in order, for the press of `window`.
    /// Each outcome is kept in the control log, and the first piece that nobody took is returned; a
    /// refused or unconfirmed control is reconciled from the engine's own snapshot, never retried
    /// blind.
    pub(super) fn drain_session_effects(&mut self, window: Option<WindowId>) -> Result<(), HostError> {
        self.follow_started_chats();
        let effects = self.conversation.session.take_effects();
        let sent = approval_desk::controls_of(effects).into_iter().map(|control| self.send_control(window, control));
        sent.fold(Ok(()), Result::and)
    }

    /// Hands `control` to the engine and keeps its outcome. An engine that starts on demand is asked
    /// off this thread; `window` is told at once when nobody can take it, and later when it failed.
    pub(super) fn send_control(&mut self, window: Option<WindowId>, control: EngineControl) -> Result<(), HostError> {
        // No engine makes transcripts: the cloud does, for the host.
        let made_here = match &control {
            EngineControl::StartTranscript { key, kind, url } if self.makes_transcripts() => {
                Some(self.start_transcript(key, *kind, url))
            }
            EngineControl::CancelTranscript { key, job } if self.makes_transcripts() => {
                self.cancel_transcript(key, job.clone());
                Some(Ok(()))
            }
            _ => None,
        };
        if let Some(result) = made_here {
            self.keep_control(control, result);
            return Ok(result?);
        }
        if let Some(engine) = self.server.engine.clone() {
            let asked = control.clone();
            let queued = self.submit_job(window, HostJob::Control(control.clone()), move || {
                let result = engine.control(&asked);
                HostOutcome::Control { control: asked, result }
            });
            // Nothing reached the engine.
            return queued.map_err(|busy| {
                self.keep_control(control, Err(ControlFailure::EngineOffline));
                busy.into()
            });
        }
        let result = match &self.server.engine_control {
            Some(engine) => engine.control(&control),
            None => Err(ControlFailure::EngineOffline),
        };
        self.keep_control(control, result);
        Ok(result?)
    }

    /// Keeps the outcome of `control`. A transcript nobody makes has failed: its file is sent as it is.
    fn keep_control(&mut self, control: EngineControl, result: Result<(), ControlFailure>) {
        if let (EngineControl::StartTranscript { key, .. }, Err(failure)) = (&control, result) {
            let state = TranscriptPrefetchState::Failed { reason: failure.to_string() };
            // Progress of a transcript no draft holds any more changes nothing.
            self.conversation
                .session
                .apply(codepuppy_session::Command::TranscriptProgress { prefetch: key.clone(), state })
                .ok();
            self.kernel.generation += 1;
        }
        self.conversation.controls.push((control, result));
    }

    /// Keeps how `control` ended. A turn or a queued item that was not changed is shown as the
    /// engine has it, so the press can be made again.
    pub(super) fn control_ended(
        &mut self,
        control: EngineControl,
        result: Result<(), ControlFailure>,
        current: bool,
    ) -> Option<HostError> {
        if let (
            Err(_),
            true,
            EngineControl::Interrupt { session, .. }
            | EngineControl::SetDelivery { session, .. }
            | EngineControl::CancelQueued { session, .. },
        ) = (result, current, &control)
        {
            self.server.news.read_again(session.clone());
        }
        // The attachment itself says that it has no transcript; it can be sent all the same.
        let of_transcript =
            matches!(control, EngineControl::StartTranscript { .. } | EngineControl::CancelTranscript { .. });
        self.keep_control(control, result);
        result.err().filter(|_| !of_transcript).map(HostError::from)
    }

    /// Whether the engine can be asked about a running turn now. The session domain asks once per
    /// turn, so it is only told when the question can leave. One that `stops` a turn finds a place even
    /// while the lane is full of others.
    fn control_ready(&self, stops: bool) -> Result<(), HostError> {
        if !self.engine_reachable() {
            return Err(ControlFailure::EngineOffline.into());
        }
        if self.server.engine.is_some() {
            if stops { self.kernel.lanes.control.has_kept_room() } else { self.kernel.lanes.control.has_room() }?;
        }
        Ok(())
    }

    /// What is dropped on `window` now is for.
    pub(super) fn drop_target(&self, window: WindowId) -> DropTarget {
        DropTarget {
            draft: self.draft_key(window),
            account_epoch: self.fence().account_epoch,
            sessions: self.conversation.session.snapshot().admitted.keys().cloned().collect(),
        }
    }

    /// The draft that files dropped on `target` go to, with `window` in the chat `shown` by now: the one
    /// they were dropped on, or the one of the session that a new chat became since. Without a folder
    /// open there was none, and it is the first chat the window has.
    fn dropped_on(&self, target: &DropTarget, shown: Option<&DraftKey>) -> Option<DraftKey> {
        let Some(asked) = &target.draft else { return shown.cloned() };
        let admitted = &self.conversation.session.snapshot().admitted;
        let became = shown.filter(|now| {
            let started = |session| admitted.contains_key(session) && !target.sessions.contains(session);
            asked.session.is_none() && now.workspace == asked.workspace && now.session.as_ref().is_some_and(started)
        });
        Some(became.unwrap_or(asked).clone())
    }

    /// Attaches `files` to the chat they were dropped on, whichever chat `window` is in by now. The
    /// window shows them there only while it is still in that chat.
    pub(super) fn attach_dropped(
        &mut self,
        window: WindowId,
        target: &DropTarget,
        files: Vec<PathBuf>,
    ) -> Result<(), HostError> {
        let shown = self.draft_key(window);
        let key = self.dropped_on(target, shown.as_ref());
        let stays = key == shown;
        if stays {
            self.switch_surface(window, Surface::Conversation);
        }
        // A folder that no window has open any more is another workspace when it is opened again: its
        // drafts are out of reach.
        let open = |key: &DraftKey| {
            self.windows.contains_key(&window)
                && self
                    .windows
                    .values()
                    .filter_map(|state| state.chat.as_ref())
                    .any(|chat| chat.workspace == key.workspace)
        };
        let key = key.filter(open).ok_or(HostError::NoWorkspace)?;
        let mut taken = Ok(());
        // One that is refused keeps none of the others away.
        for path in files {
            let typed = if stays { path.to_string_lossy().into_owned() } else { String::new() };
            taken = taken.and(self.attach_file(window, key.clone(), path, typed));
        }
        taken
    }

    /// Attaches the file whose path `window` typed, seen from its chat's folder.
    fn attach_typed_file(&mut self, window: WindowId) -> Result<(), HostError> {
        let key = self.draft_key(window).ok_or(HostError::NoWorkspace)?;
        let state = self.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
        let folder = state.chat.as_ref().map(|chat| chat.directory.as_str()).ok_or(HostError::NoWorkspace)?;
        let path: PathBuf = Path::new(folder).join(state.attachment_input.trim());
        let typed = std::mem::take(&mut state.attachment_input);
        self.attach_file(window, key, path, typed)
    }

    /// Attaches the file at `path` to the draft of `key`, a draft of `window`. Its chip shows at once; the
    /// file is read off the frame, and the digest of an audio or video file starts its transcript
    /// (#233). When it cannot be read, `window` says so and has `typed` in its field again.
    fn attach_file(&mut self, window: WindowId, key: DraftKey, path: PathBuf, typed: String) -> Result<(), HostError> {
        let attachment = conversation_binding::file_attachment(&path);
        let name = attachment.filename.as_deref().unwrap_or_default();
        let media = classify_attachment(name, &attachment.mime).media().is_some();
        let url = attachment.url.clone();
        let draft = self.conversation.session.snapshot().drafts.get(&key);
        let added = !draft.is_some_and(|draft| draft.attachments.iter().any(|held| held.url == url));
        let reading = ReadingFile { window, key: key.clone(), url, typed, added };
        self.kernel.generation += 1;
        self.conversation.session.apply(codepuppy_session::Command::AttachUnread { key, attachment })?;

        let (asked, unread) = (reading.clone(), reading.clone());
        let abandoned = move |core: &mut HostCore, _: &ReceiptTag| {
            core.attachment_refused(&unread);
        };
        let work = move || -> HostApply {
            let read = read_attachment(&path, media);
            Box::new(move |core, tag, _| {
                core.attachment_read(tag, &asked, read);
                None
            })
        };
        self.submit_lane_work_or(Some(window), LaneName::Folder, abandoned, work).map_err(|busy| {
            self.attachment_refused(&reading);
            busy.into()
        })
    }

    /// The file of an attachment was read. A file that cannot be read leaves the draft, and its
    /// path is back in the field.
    fn attachment_read(
        &mut self,
        tag: &ReceiptTag,
        file: &ReadingFile,
        read: Result<Option<Sha256Digest>, ContainmentError>,
    ) {
        match read {
            Ok(content) => {
                let (key, url) = (file.key.clone(), file.url.clone());
                // Ending the read of a file no draft holds any more changes nothing.
                self.conversation.session.apply(codepuppy_session::Command::AttachmentRead { key, url, content }).ok();
                // The chip says when nobody makes its transcript.
                self.drain_session_effects(None).ok();
            }
            Err(_) => {
                let same_account = tag.fence.account_epoch == self.fence().account_epoch;
                if self.attachment_refused(file)
                    && same_account
                    && let Some(state) = self.windows.get_mut(&file.window)
                {
                    state.job_error = Some(HostError::OperationRefused(Message::AutomationRunFailed));
                }
            }
        }
    }

    /// Takes back an attached file: the draft and the field are as they were before it. Nothing
    /// is left to take back once the draft was sent or the file removed.
    fn attachment_refused(&mut self, file: &ReadingFile) -> bool {
        use codepuppy_session::Command as SessionCommand;
        let Some(key) = self.conversation.session.snapshot().media.reading_draft(&file.key, &file.url) else {
            return false;
        };
        let url = file.url.clone();
        let undone = if file.added {
            SessionCommand::RemoveDraftAttachment { key, url }
        } else {
            SessionCommand::AttachmentRead { key, url, content: None }
        };
        // Neither can fail.
        self.conversation.session.apply(undone).ok();
        self.drain_session_effects(None).ok();
        if let Some(state) = self.windows.get_mut(&file.window)
            && state.attachment_input.is_empty()
        {
            state.attachment_input.clone_from(&file.typed);
        }
        true
    }

    /// Takes the attachment at `index` off `window`'s draft. A transcript nothing else needs ends.
    fn remove_attachment(&mut self, window: WindowId, index: usize) -> Result<(), HostError> {
        let key = self.draft_key(window).ok_or(HostError::NoWorkspace)?;
        let draft = self.conversation.session.snapshot().drafts.get(&key);
        let Some(url) = draft.and_then(|draft| draft.attachments.get(index)).map(|held| held.url.clone()) else {
            return Ok(());
        };
        self.kernel.generation += 1;
        self.conversation.session.apply(codepuppy_session::Command::RemoveDraftAttachment { key, url })?;
        // The file is off the draft either way; a cancel that found no engine has nothing to end.
        self.drain_session_effects(None).ok();
        Ok(())
    }

    /// Asks for the history of `session` when this host shows nothing of it yet, or could not read it
    /// before. The engine holds it: one that does not run is started for it, off the frame. `window`
    /// is told when it cannot be read.
    pub(super) fn open_history(&mut self, window: WindowId, session: &SessionId) -> Result<(), HostError> {
        if let Some(chat) = self.windows.get(&window).and_then(|state| state.chat.as_ref()) {
            let opened =
                codepuppy_session::Command::ChatOpened { session: session.clone(), directory: chat.directory.clone() };
            // Opening a chat cannot fail.
            self.conversation.session.apply(opened).ok();
        }
        let shown = self
            .conversation
            .session
            .snapshot()
            .timeline(session)
            .is_some_and(|timeline| !timeline.awaiting_snapshot())
            && !self.server.news.is_awaited(session);
        if shown || self.server.engine.is_none() {
            return Ok(());
        }
        if self.engine_reachable() {
            self.read_for(window, session.clone());
            return Ok(());
        }
        let asked = session.clone();
        let owner = LeaseOwner::Session { id: asked.clone() };
        self.start_engine_for(window, owner, "conversation.open", move |core, runs| {
            if runs {
                core.read_for(window, asked);
            }
        })
    }

    /// Starts the engine for what `window` asked for, off the frame. `then` hears whether it runs, before
    /// what is due is read from it; the window is told when it does not.
    pub(super) fn start_engine_for(
        &mut self,
        window: WindowId,
        owner: LeaseOwner,
        subject: &'static str,
        then: impl FnOnce(&mut HostCore, bool) + Send + 'static,
    ) -> Result<(), HostError> {
        let Some(engine) = self.server.engine.clone() else { return Ok(()) };
        let work = move || -> HostApply {
            let started = engine.request_blocking(owner, EngineDemand::user(subject));
            let started = started.map(|held| drop(EngineHold::new(engine, held)));
            Box::new(move |core, tag, _| {
                then(core, started.is_ok());
                core.kernel.generation += 1;
                if started.is_ok() {
                    // Takes over the engine that started, and reads what is due from it.
                    core.follow_engine();
                    return None;
                }
                let same_account = tag.fence.account_epoch == core.fence().account_epoch;
                same_account.then(|| ControlFailure::EngineOffline.into())
            })
        };
        Ok(self.submit_lane_work(Some(window), LaneName::Engine, work)?)
    }

    pub(super) fn conversation_props(&self, window: WindowId, state: &WindowState) -> feature_conversation::ViewProps {
        let key = self.draft_key(window);
        let session = state.chat.as_ref().and_then(|chat| chat.session.as_ref());
        let approval = self.approvals.view.shown_in(state);
        let snapshot = self.conversation.session.snapshot();
        // The committed preference, which every frame reads again: an edit applies once it landed.
        let general = ui_value(&self.settings.shared_snapshot()).general;
        let show_reasoning = general.show_reasoning_summaries;
        let mut props =
            conversation_binding::props(snapshot, key.as_ref(), approval, state.preedit.clone(), show_reasoning);
        props.choosing_tier = state.choosing_tier;
        props.os_sandbox = codepuppy_platform::host_target() == codepuppy_platform::HostTarget::MacOs;
        if let Some(card) = props.approval.as_mut()
            && approval.is_some_and(|asked| matches!(asked.facts.action, ApprovalAction::ComputerUse { .. }))
        {
            // It is allowed for the session at most, which the card says next to the button.
            let catalog = codepuppy_ui::I18nCatalog::new(self.kernel.locale);
            let [always, session] =
                [Message::ApprovalAllowAlways, Message::ApprovalAllowSession].map(|message| catalog.text(message));
            card.allow_always = true;
            card.scope_detail = format!("{}\n{always}：{session}", card.scope_detail).trim().to_owned();
        }
        if props.approval.is_none() {
            // What the engine waits for comes first.
            props.approval = self.upload_card(window).map(|(_, card)| card);
        }
        props.attachment_input.clone_from(&state.attachment_input);
        props.chats = self.past_chats(state);
        props.chats_loading = state.chat.as_ref().is_some_and(|chat| self.server.news.lists_chats_of(&chat.directory));
        props.chat_query = state.chat_search.clone().unwrap_or_default();
        // Where this window scrolled in this session: it outlives a switch to another page.
        if let Some(session) = session {
            let viewport = ViewportKey { window, session: session.clone() };
            props.anchor = conversation_binding::page_anchor(snapshot, session, &snapshot.scroll_anchor(&viewport));
            let folds = conversation_binding::ToolCardFolds {
                shell_expanded: general.shell_tool_parts_expanded,
                edit_expanded: general.edit_tool_parts_expanded,
                turned: &state.turned_cards,
            };
            conversation_binding::fold_cards(&mut props, snapshot, session, folds);
        }
        props
    }

    /// The past chats of the folder of a window that match what it searches for; `None` while it lists none.
    pub(super) fn past_chats(&self, state: &WindowState) -> Option<Vec<feature_conversation::ChatView>> {
        let query = state.chat_search.as_ref()?;
        let untitled = codepuppy_ui::I18nCatalog::new(self.kernel.locale).text(Message::ConversationUntitled);
        let listed = |chat: &ChatSlot| {
            conversation_binding::past_chats(self.conversation.session.snapshot(), &chat.directory, query, untitled)
        };
        Some(state.chat.as_ref().map(listed).unwrap_or_default())
    }

    /// The question `window` shows on its conversation page.
    pub(super) fn elicitation_in(&self, window: WindowId) -> Option<&Elicitation> {
        self.conversation.session.snapshot().elicitation_in(self.chat_session(window).as_ref())
    }

    /// The text field of the question on the page of `window` that is keyed `key`, with its text.
    pub(super) fn elicitation_text(&self, window: WindowId, key: &str) -> Option<(PageTextField, String)> {
        let field = feature_conversation::elicitation_field(key)?;
        self.windows.get(&window).filter(|state| state.summary.surface == Surface::Conversation)?;
        let asked = self.elicitation_in(window).filter(|asked| asked.is_open())?;
        let (_, asked_for) = asked.active().into_iter().find(|(index, _)| *index == field)?;
        Some((PageTextField::Elicitation(field), asked.typed(&asked_for.key).to_owned()))
    }

    /// Fills in the field at index `field` of the question `window` shows.
    pub(super) fn fill_elicitation(&mut self, window: WindowId, field: usize, edit: ElicitationEdit) {
        let Some(id) = self.pressed_elicitation(window) else { return };
        // An edit of a question that is over changes nothing.
        self.conversation.session.apply(codepuppy_session::Command::EditElicitation { id, field, edit }).ok();
        self.kernel.generation += 1;
    }

    /// The question a press in `window` is about: the one it shows, unless its last frame drew another.
    fn pressed_elicitation(&self, window: WindowId) -> Option<ElicitationRequestId> {
        let shown = self.elicitation_in(window)?.prompt.id.clone();
        let drawn = self.windows.get(&window)?.presented.as_ref();
        drawn.is_none_or(|drawn| drawn.elicitation.as_ref() == Some(&shown)).then_some(shown)
    }

    /// Tells the engine what the user made of the question `window` shows, once and off this thread. The
    /// card stays until it took that.
    fn settle_elicitation(&mut self, window: WindowId, verdict: ElicitationVerdict) -> Result<(), HostError> {
        let Some(id) = self.pressed_elicitation(window) else { return Ok(()) };
        let Some(reply) = self.conversation.session.settle_elicitation(&id, verdict) else { return Ok(()) };
        self.kernel.generation += 1;
        let engine = match (&self.server.engine, &self.server.engine_control) {
            (Some(engine), _) => Arc::clone(engine) as Arc<dyn EngineControlPort>,
            (None, Some(engine)) => Arc::clone(engine),
            (None, None) => {
                return self.elicitation_replied(reply, Err(ControlFailure::EngineOffline)).map_or(Ok(()), Err);
            }
        };
        let (unsent, unheard) = (reply.clone(), reply.clone());
        let abandoned = move |core: &mut Self, _: &ReceiptTag| {
            core.elicitation_replied(unheard, Err(ControlFailure::Unconfirmed));
        };
        let tell = move || -> HostApply {
            let result = engine.settle_elicitation(&reply);
            Box::new(move |core, _, _| core.elicitation_replied(reply, result))
        };
        self.submit_lane_work_or(Some(window), LaneName::Control, abandoned, tell).map_err(|busy| {
            self.elicitation_replied(unsent, Err(ControlFailure::Unconfirmed));
            busy.into()
        })
    }

    /// What became of `reply`. The card says itself that an answer was not taken; that there was no engine
    /// to take it is told besides. One that may have arrived is not sent again by itself: the engine is asked
    /// whether it still waits.
    fn elicitation_replied(
        &mut self,
        reply: ElicitationReply,
        result: Result<(), ControlFailure>,
    ) -> Option<HostError> {
        let id = reply.id.clone();
        if result == Err(ControlFailure::Unconfirmed) {
            self.server.news.question_uncertain(&id);
        }
        // Hearing back cannot fail.
        self.conversation.session.apply(codepuppy_session::Command::ElicitationReplied { reply, result }).ok();
        self.kernel.generation += 1;
        let waits = self.conversation.session.snapshot().elicitations.contains_key(&id);
        result.err().filter(|failure| waits && *failure == ControlFailure::EngineOffline).map(HostError::from)
    }
}

impl DesktopHost {
    /// A press on the conversation page.
    pub fn conversation_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let (scroll, action) = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let mut props = core.conversation_props(window, state);
            if let Some(drawn) = &state.presented {
                // The press was made on the list as it was drawn.
                props.chats.clone_from(&drawn.chats);
            }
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
        let anchor = conversation_binding::session_anchor(core.conversation.session.snapshot(), &session, page);
        let viewport = ViewportKey { window, session };
        core.conversation.session.apply(codepuppy_session::Command::SetScrollAnchor { viewport, anchor })?;
        core.kernel.generation += 1;
        Ok(())
    }

    /// Forwards a conversation page action. Drafts and sends go the same way as on the models
    /// page; stop and steer go through the session domain, whose effects reach the engine.
    pub fn conversation_action(&self, window: WindowId, action: ConversationAction) -> Result<(), HostError> {
        let models_action = match action {
            ConversationAction::EditDraft(text) => {
                let mut core = self.core.borrow_mut();
                let key = core.draft_key(window).ok_or(HostError::NoWorkspace)?;
                core.kernel.generation += 1;
                core.conversation.session.apply(codepuppy_session::Command::EditDraft { key, text })?;
                return Ok(());
            }
            ConversationAction::Send => ModelsAction::Send,
            ConversationAction::SendWith(delivery) => ModelsAction::SendWith(delivery),
            ConversationAction::ReconcileNow => ModelsAction::Reconcile,
            ConversationAction::Stop => {
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                // Whether or not an engine still answers.
                core.stop_computer_use();
                core.control_ready(true)?;
                core.mark(StartupMilestone::InputReady);
                core.kernel.generation += 1;
                core.conversation.session.apply(codepuppy_session::Command::RequestStop { session })?;
                return core.drain_session_effects(Some(window));
            }
            ConversationAction::SteerQueued(item) => {
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                core.control_ready(false)?;
                core.kernel.generation += 1;
                core.conversation.session.apply(codepuppy_session::Command::RequestSteer { session, item })?;
                return core.drain_session_effects(Some(window));
            }
            ConversationAction::CancelQueued(item) => {
                // The engine owns the queue; its inbox event takes the item off the timeline.
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                core.kernel.generation += 1;
                return core.send_control(Some(window), EngineControl::CancelQueued { session, item });
            }
            ConversationAction::OpenPreview(resource) => return self.open_preview(window, resource),
            // A press queues the decision; its policy rule, journal and reply are written off the
            // frame and the card leaves at once.
            ConversationAction::AnswerApproval(answer) => return self.submit_approval(window, answer),
            ConversationAction::Attach => return self.core.borrow_mut().attach_typed_file(window),
            ConversationAction::RemoveAttachment(index) => {
                return self.core.borrow_mut().remove_attachment(window, index);
            }
            ConversationAction::ToggleTiers => {
                let mut core = self.core.borrow_mut();
                let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
                state.choosing_tier = !state.choosing_tier;
                core.kernel.generation += 1;
                return Ok(());
            }
            ConversationAction::SelectTier(tier) => return self.select_tier(window, tier),
            ConversationAction::ToggleChats => {
                let mut core = self.core.borrow_mut();
                let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
                let opens = state.chat_search.is_none();
                state.chat_search = opens.then(String::new);
                core.kernel.generation += 1;
                return if opens { core.look_for_chats(window) } else { Ok(()) };
            }
            ConversationAction::NewChat => return self.go_to_chat(window, None),
            ConversationAction::OpenChat(session) => return self.go_to_chat(window, Some(session)),
            ConversationAction::PickElicitation { field, option } => {
                self.core.borrow_mut().fill_elicitation(window, field, ElicitationEdit::Pick(option));
                return Ok(());
            }
            ConversationAction::SubmitElicitation => {
                return self.core.borrow_mut().settle_elicitation(window, ElicitationVerdict::Submit);
            }
            ConversationAction::CancelElicitation => {
                return self.core.borrow_mut().settle_elicitation(window, ElicitationVerdict::Cancel);
            }
            ConversationAction::ToggleToolCard(item) => {
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                let Some(card) =
                    conversation_binding::tool_call_at(core.conversation.session.snapshot(), &session, item)
                else {
                    return Ok(());
                };
                let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
                if !state.turned_cards.remove(&card) {
                    state.turned_cards.insert(card);
                }
                core.kernel.generation += 1;
                return Ok(());
            }
        };
        self.models_action(window, models_action)
    }

    /// The next prompts of the chat `window` shows go out in `tier`. A prompt that was sent keeps the one
    /// it named, with the turn and the subagents it drives, and so does every other chat; no engine is
    /// started again for it (EP-08).
    fn select_tier(&self, window: WindowId, tier: PermissionTier) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let key = core.draft_key(window).ok_or(HostError::NoWorkspace)?;
        core.conversation.session.apply(codepuppy_session::Command::SelectTier { key, tier })?;
        if let Some(state) = core.windows.get_mut(&window) {
            state.choosing_tier = false;
        }
        core.kernel.generation += 1;
        Ok(())
    }

    /// Shows the chat `session` in `window`, or a new one, and closes the list it was picked from. What was
    /// typed and attached in either chat stays with it, and so does where the window scrolled.
    fn go_to_chat(&self, window: WindowId, session: Option<SessionId>) -> Result<(), HostError> {
        if let Some(state) = self.core.borrow_mut().windows.get_mut(&window) {
            state.chat_search = None;
        }
        self.open_chat_session(window, session)
    }

    /// Engine controls sent so far, with their outcome, oldest first.
    pub fn engine_controls(&self) -> Vec<(EngineControl, Result<(), ControlFailure>)> {
        self.core.borrow().conversation.controls.clone()
    }

    /// Switches `window` to `session` in its current workspace (`None` is the new-chat slot). A
    /// session this host shows nothing of yet is read from the engine in the background; an error
    /// says that this could not be asked for, with the window in the session all the same.
    pub fn open_chat_session(&self, window: WindowId, session: Option<SessionId>) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let chat = core.windows.get(&window).and_then(|state| state.chat.clone()).ok_or(HostError::NoWorkspace)?;
        if session.is_none() {
            core.leave_started_chat(window, chat.workspace.clone());
        }
        core.enter_chat(window, chat.workspace, chat.directory, session.clone());
        core.kernel.generation += 1;
        session.map_or(Ok(()), |session| core.open_history(window, &session))
    }

    /// One event of the engine's live stream for `session`.
    pub fn session_live_event(&self, session: SessionId, event: LiveEvent) -> LiveOutcome {
        self.core.borrow_mut().live_event(session, event)
    }

    /// The running engine asks the user something for a connector or a hook (`form.created`).
    pub fn elicitation_asked(&self, prompt: ElicitationPrompt) {
        self.core.borrow_mut().elicitation_asked(prompt);
    }

    /// The engine no longer waits for the answer of `id` (`form.replied`, `form.cancelled`): it was
    /// answered here or by another client, taken back, or waited too long.
    pub fn elicitation_settled(&self, id: ElicitationRequestId, resolution: ElicitationResolution) {
        self.core.borrow_mut().elicitation_settled(id, resolution);
    }

    /// The history snapshot the engine returned for `session` (after a reconnect, or on open).
    pub fn session_history(&self, session: SessionId, snapshot: HistorySnapshot) -> Result<MergeReport, HostError> {
        self.core.borrow_mut().history_arrived(session, snapshot)
    }

    /// The engine event stream dropped: every timeline waits for a history snapshot first.
    pub fn session_stream_disconnected(&self) {
        let mut core = self.core.borrow_mut();
        core.kernel.generation += 1;
        // Marking the stream down cannot fail.
        core.conversation.session.apply(codepuppy_session::Command::StreamDisconnected).ok();
    }

    /// The event stream is back under `generation`.
    pub fn session_stream_reconnected(&self, generation: EngineGeneration) {
        let mut core = self.core.borrow_mut();
        if let Some(engine) = &core.server.engine {
            engine.generation_seen(generation);
        }
        core.advance_engine_generation(generation);
        core.kernel.generation += 1;
        core.conversation.session.apply(codepuppy_session::Command::StreamReconnected { generation }).ok();
    }

    /// The tool bindings the host verified; only these keep a first-party authority (#587).
    pub fn set_trusted_tool_bindings(&self, bindings: TrustedBindingSet) {
        let mut core = self.core.borrow_mut();
        core.kernel.generation += 1;
        // Kept so a data clear's fresh session domain trusts the same bindings.
        core.conversation.trusted = Some(bindings.clone());
        core.conversation.session.apply(codepuppy_session::Command::SetTrustedToolBindings { bindings }).ok();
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
        core.kernel.generation += 1;
        core.conversation.session.apply(codepuppy_session::Command::AttachToDraft { key, attachment, content })?;
        core.drain_session_effects(Some(window))
    }

    /// Progress of a transcript the engine is producing.
    pub fn transcript_progress(&self, prefetch: PrefetchKey, state: TranscriptPrefetchState) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        core.kernel.generation += 1;
        core.conversation.session.apply(codepuppy_session::Command::TranscriptProgress { prefetch, state })?;
        Ok(())
    }
}
