//! Conversation use cases: the timeline, stop and steer, engine events and attachments.

use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::{ElicitationRequestId, PartId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::session::{ElicitationPrompt, ElicitationResolution};
use codepuppy_permissions::fingerprint::ApprovalAction;
use codepuppy_platform::fs_identity::{ContainmentError, directory_identity, resolve_contained_file};
use codepuppy_platform::release_manifest::observe_file;
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_session::{
    Elicitation, ElicitationEdit, ElicitationReply, ElicitationVerdict, StartedChat, classify_attachment,
};
use codepuppy_ui::Message;

use self::sending::WaitingSend;
use super::engine_events::{EngineEffect, TurnChange, Wanted};
use super::use_cases::HostEffect;
use super::*;
use crate::composition::engine::{EngineDemand, EngineHold};
use crate::shell::DropTarget;
use crate::windows::PageTextField;

mod sending;

/// The conversations: drafts, timelines and submissions keyed by window, workspace and session.
#[derive(Default)]
pub(super) struct ConversationScope {
    session: SessionService,
    /// The tool bindings the host last verified; they outlive a data clear.
    trusted: Option<TrustedBindingSet>,
    /// What the engine was asked about running turns, with what it answered.
    controls: Vec<(EngineControl, Result<(), ControlFailure>)>,
    /// The messages that wait for an engine or for what is not known yet, in the order they were sent.
    waiting: Vec<WaitingSend>,
    /// Why the last send of a chat went nowhere, until it is read there or the chat sends again.
    unsent: BTreeMap<DraftKey, Unsent>,
    /// The new chats that became sessions in this run, in that order.
    became: Vec<StartedChat>,
}

/// Why a message went nowhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Unsent {
    /// It never left.
    Stopped(SendNotice),
    /// What its window would have been told at once, had it still been in that chat.
    Refused(HostError),
}

/// What the conversations had of the data root as a clear began to empty it.
pub(super) struct LeftChats {
    session: SessionService,
    unsent: BTreeMap<DraftKey, Unsent>,
}

/// What a window keeps of the conversation page.
#[derive(Default)]
pub(crate) struct ConversationWindow {
    /// The attachment path the window typed and has not attached.
    attachment_input: String,
    /// What the input method composes for a draft.
    composing: Option<Composition>,
    /// The tier selector of the conversation page is open.
    choosing_tier: bool,
    /// What the window searches the past chats for; `None` while their list is closed.
    chat_search: Option<String>,
    /// The tool cards this window opened or folded against what the settings say.
    turned_cards: BTreeSet<PartId>,
}

/// A composition of the input method.
#[derive(Default)]
struct Composition {
    /// The draft it was begun in, whatever chat the window goes to; `None` without a folder open.
    of: Option<DraftKey>,
    /// Empty once it ended: what it comes to is said with that, before the window is polled again.
    text: String,
}

impl WindowPart for ConversationWindow {
    /// How a composition that was open goes on is said by the input method.
    fn take_back(&mut self, left: Self, _: bool) {
        put_back(&mut self.attachment_input, left.attachment_input);
        self.choosing_tier |= left.choosing_tier;
        self.chat_search = self.chat_search.take().or(left.chat_search);
        self.turned_cards.extend(left.turned_cards);
    }
}

impl ConversationWindow {
    pub(crate) const fn attachment_input(&self) -> &str {
        self.attachment_input.as_str()
    }

    /// What is composed for the draft of `key`.
    pub(crate) fn preedit(&self, key: Option<&DraftKey>) -> Option<&str> {
        let open = self.composing.as_ref().filter(|open| open.of.as_ref() == key)?;
        (!open.text.is_empty()).then_some(open.text.as_str())
    }

    pub(crate) fn chat_search(&self) -> Option<&str> {
        self.chat_search.as_deref()
    }
}

/// What the conversations do for others, and for their own receipts.
pub(super) enum ConversationEffect {
    /// The engine admitted a prompt.
    Admitted,
    /// `window` closed with a prompt nobody will look for any more.
    GiveUp(WindowId),
    /// The session domain has work for the engine that no press waits for.
    Drain,
    /// `text` belongs to the draft of `key` again, unless something was typed there since.
    GiveBack { key: DraftKey, text: String },
    /// A message of the chat `key` was refused, and its draft holds another one by now.
    Refused { key: DraftKey, error: HostError },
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

impl ConversationScope {
    pub(super) fn snapshot(&self) -> &SessionSnapshot {
        self.session.snapshot()
    }

    /// Whether a message waits for the engine to start.
    pub(super) fn is_starting(&self) -> bool {
        self.waiting.iter().any(WaitingSend::waits_for_engine)
    }

    /// How many messages wait, for whatever it is.
    pub(super) fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// Why the last send of the chat `key` went nowhere.
    pub(super) fn unsent(&self, key: &DraftKey) -> Option<&Unsent> {
        self.unsent.get(key)
    }

    /// What `asked` is by now, when `before` new chats had become sessions as it was asked: the session the new
    /// chat of that slot became next, or what it was.
    fn became_since(&self, asked: &DraftKey, before: usize) -> DraftKey {
        let since = self.became.get(before..).unwrap_or_default();
        let session = since.iter().find(|started| started.slot == *asked).map(|started| started.session.clone());
        DraftKey { session: session.or_else(|| asked.session.clone()), ..asked.clone() }
    }

    /// The data root was emptied, and the sessions with it.
    pub(super) fn chats_erased(&mut self) {
        self.became.clear();
    }

    /// The data root is emptied: drafts, timelines, submissions and scroll positions all go. What was
    /// written for new chats stays when it was `written_since`: it is of no chat that goes. Returns all there
    /// was.
    pub(super) fn cleared(&mut self, written_since: bool) -> LeftChats {
        self.waiting.retain(|send| written_since && send.key().session.is_none());
        let unsent = self.unsent.clone();
        self.unsent.retain(|key, _| written_since && key.session.is_none());
        let before = std::mem::replace(&mut self.session, SessionService::new());
        if let Some(bindings) = self.trusted.clone() {
            self.session.apply(codepuppy_session::Command::SetTrustedToolBindings { bindings }).ok();
        }
        let SessionSnapshot { drafts, picked_models, chosen_tiers, .. } = before.snapshot().clone();
        let mut keep = |key: &DraftKey, command| {
            if written_since && key.session.is_none() {
                // Taken as it was before.
                self.session.apply(command).ok();
            }
        };
        for (key, draft) in drafts {
            let (of, attachments) = (key.clone(), draft.attachments);
            keep(&key, codepuppy_session::Command::EditDraft { key: of.clone(), text: draft.text });
            keep(&key, codepuppy_session::Command::SetDraftAttachments { key: of, attachments });
        }
        for (key, pick) in picked_models {
            keep(&key, codepuppy_session::Command::PickModel { key: key.clone(), pick });
        }
        for (key, tier) in chosen_tiers {
            keep(&key, codepuppy_session::Command::SelectTier { key: key.clone(), tier });
        }
        LeftChats { session: before, unsent }
    }

    /// The data root was not emptied after all: the chats are those of `before` again, with what was written,
    /// attached and chosen since.
    pub(super) fn returned(&mut self, before: LeftChats) {
        let LeftChats { session, mut unsent } = before;
        unsent.append(&mut self.unsent);
        self.unsent = unsent;
        let since = std::mem::replace(&mut self.session, session);
        self.session.go_on_after(since);
    }

    /// Keeps the outcome of `control`. A transcript nobody makes has failed: its file is sent as it is.
    fn keep_control(&mut self, control: EngineControl, result: Result<(), ControlFailure>) {
        if let (EngineControl::StartTranscript { key, .. }, Err(failure)) = (&control, result) {
            let state = TranscriptPrefetchState::Failed { reason: failure.to_string() };
            // Progress of a transcript no draft holds any more changes nothing.
            self.session.apply(codepuppy_session::Command::TranscriptProgress { prefetch: key.clone(), state }).ok();
        }
        self.controls.push((control, result));
    }

    /// Keeps how `control` ended. A turn or a queued item that was not changed is shown as the
    /// engine has it, so the press can be made again.
    fn control_ended(
        &mut self,
        control: EngineControl,
        result: Result<(), ControlFailure>,
        effects: &mut Effects,
    ) -> Option<HostError> {
        if let (
            Err(_),
            EngineControl::Interrupt { session, .. }
            | EngineControl::SetDelivery { session, .. }
            | EngineControl::CancelQueued { session, .. },
        ) = (result, &control)
        {
            effects.raise(EngineEffect::ReadAgain(session.clone()));
        }
        // The attachment itself says that it has no transcript; it can be sent all the same.
        let of_transcript =
            matches!(control, EngineControl::StartTranscript { .. } | EngineControl::CancelTranscript { .. });
        self.keep_control(control, result);
        result.err().filter(|_| !of_transcript).map(HostError::from)
    }

    /// What became of `reply`. The card says itself that an answer was not taken; that there was no engine
    /// to take it is told besides. One that may have arrived is not sent again by itself: the engine is asked
    /// whether it still waits.
    fn elicitation_replied(
        &mut self,
        reply: ElicitationReply,
        result: Result<(), ControlFailure>,
        effects: &mut Effects,
    ) -> Option<HostError> {
        let id = reply.id.clone();
        if result == Err(ControlFailure::Unconfirmed) {
            effects.settle(EngineEffect::QuestionUncertain(id.clone()));
        }
        // Hearing back cannot fail.
        self.session.apply(codepuppy_session::Command::ElicitationReplied { reply, result }).ok();
        let waits = self.session.snapshot().elicitations.contains_key(&id);
        result.err().filter(|failure| waits && *failure == ControlFailure::EngineOffline).map(HostError::from)
    }
}

impl Own<'_, ConversationScope> {
    /// The new chat of `slot` is `session` from now on, with what is said of it and composed in it.
    fn chat_became(&mut self, slot: DraftKey, session: SessionId) {
        let key = DraftKey { session: Some(session.clone()), ..slot.clone() };
        if let Some(open) = self.window(slot.window).and_then(|part| part.composing.as_mut())
            && open.of.as_ref() == Some(&slot)
        {
            open.of = Some(key.clone());
        }
        if let Some(why) = self.unsent.remove(&slot) {
            self.unsent.insert(key, why);
        }
        self.became.push(StartedChat { slot, session });
    }

    /// Why the last send of the chat `key` went nowhere, or that nothing stopped it. A window that closed has
    /// no chat to say it in.
    fn say_unsent(&mut self, key: DraftKey, why: Option<Unsent>) {
        match why {
            Some(why) if self.is_open(key.window) => drop(self.unsent.insert(key, why)),
            _ => drop(self.unsent.remove(&key)),
        }
    }

    /// The file of an attachment was read. A file that cannot be read leaves the draft, and its
    /// path is back in the field.
    fn attachment_read(
        &mut self,
        file: &ReadingFile,
        read: Result<Option<Sha256Digest>, ContainmentError>,
        effects: &mut Effects,
    ) {
        match read {
            Ok(content) => {
                let (key, url) = (file.key.clone(), file.url.clone());
                // Ending the read of a file no draft holds any more changes nothing.
                self.session.apply(codepuppy_session::Command::AttachmentRead { key, url, content }).ok();
                // The chip says when nobody makes its transcript.
                effects.look_again(ConversationEffect::Drain);
            }
            Err(error) => {
                if self.attachment_refused(file, effects) {
                    let error = HostError::OperationRefused(conversation_binding::not_attached(error));
                    effects.raise(HostEffect::Tell { window: file.window, error });
                }
            }
        }
    }

    /// Takes back an attached file: the draft and the field are as they were before it. Nothing
    /// is left to take back once the draft was sent or the file removed.
    fn attachment_refused(&mut self, file: &ReadingFile, effects: &mut Effects) -> bool {
        use codepuppy_session::Command as SessionCommand;
        let Some(key) = self.session.snapshot().media.reading_draft(&file.key, &file.url) else { return false };
        let url = file.url.clone();
        let undone = if file.added {
            SessionCommand::RemoveDraftAttachment { key, url }
        } else {
            SessionCommand::AttachmentRead { key, url, content: None }
        };
        // Neither can fail.
        self.session.apply(undone).ok();
        effects.look_again(ConversationEffect::Drain);
        if let Some(part) = self.window(file.window)
            && part.attachment_input.is_empty()
        {
            part.attachment_input.clone_from(&file.typed);
        }
        true
    }
}

impl HostCore {
    pub(super) fn conversation_effect(&mut self, effect: ConversationEffect) -> Result<(), HostError> {
        match effect {
            ConversationEffect::Admitted => self.prompt_admitted(),
            ConversationEffect::GiveUp(window) => self.give_up_unconfirmed(window),
            ConversationEffect::Drain => drop(self.drain_session_effects(None)),
            ConversationEffect::GiveBack { key, text } => {
                if self.message_written(&key).is_empty() {
                    self.write_draft(key, text)?;
                }
            }
            ConversationEffect::Refused { key, error } => self.tell_of_send(key, error),
        }
        Ok(())
    }

    /// The text of the draft of `key`.
    pub(super) fn message_written(&self, key: &DraftKey) -> &str {
        self.conversation.snapshot().drafts.get(key).map_or("", |draft| draft.text.as_str())
    }

    /// Replaces the text of the draft of `key`.
    pub(super) fn write_draft(&mut self, key: DraftKey, text: String) -> Result<(), HostError> {
        self.conversation.session.apply(codepuppy_session::Command::EditDraft { key, text })?;
        Ok(())
    }

    /// Adds `typed` to the draft of `key`.
    pub(super) fn append_draft(&mut self, key: &DraftKey, typed: &str) -> Result<(), HostError> {
        Ok(models_binding::append_draft(&mut self.conversation.session, key, typed)?)
    }

    pub(super) fn delete_backward(&mut self, key: &DraftKey) -> Result<(), HostError> {
        Ok(models_binding::delete_backward(&mut self.conversation.session, key)?)
    }

    /// The chat of `key` goes on with `pick`.
    pub(super) fn pick_for_chat(&mut self, key: DraftKey, pick: codepuppy_session::ModelPick) {
        // A pick only replaces the one before; it cannot fail.
        self.conversation.session.apply(codepuppy_session::Command::PickModel { key, pick }).ok();
    }

    /// Throws away every draft `window` composed.
    pub(super) fn discard_drafts(&mut self, window: WindowId) {
        let drafts = self.conversation.snapshot().drafts.keys();
        let keys: Vec<DraftKey> = drafts.filter(|key| key.window == window).cloned().collect();
        for key in keys {
            // Discarding a draft cannot fail.
            self.conversation.session.apply(codepuppy_session::Command::DiscardDraft { key }).ok();
        }
        self.conversation.unsent.retain(|key, _| key.window != window);
    }

    /// `window` typed `text` as the path of a file to attach.
    pub(super) fn type_attachment(&mut self, window: WindowId, text: String) {
        if let Some(part) = self.own::<ConversationScope>().window(window) {
            part.attachment_input = text;
        }
    }

    /// `window` typed `text` as its search of the past chats; a list closed since then takes nothing.
    pub(super) fn type_chat_search(&mut self, window: WindowId, text: String) {
        if let Some(query) = self.own::<ConversationScope>().window(window).and_then(|part| part.chat_search.as_mut()) {
            *query = text;
        }
    }

    /// The user read why the last send of the chat in `window` went nowhere.
    pub(super) fn unsent_read(&mut self, window: WindowId) {
        if let Some(key) = self.draft_key(window) {
            self.conversation.unsent.remove(&key);
        }
    }

    /// The input method composes `text` in `window`: what is open goes on in its draft, or another composition is
    /// begun in the draft of now.
    pub(super) fn compose_draft(&mut self, window: WindowId, text: String) {
        let now = self.draft_key(window);
        if let Some(part) = self.own::<ConversationScope>().window(window) {
            if part.composing.as_ref().is_none_or(|open| open.text.is_empty()) && !text.is_empty() {
                part.composing = Some(Composition { of: now, ..Composition::default() });
            }
            if let Some(open) = part.composing.as_mut() {
                open.text = text;
            }
        }
    }

    /// The input method composes for no draft of `window` any more.
    pub(super) fn drop_composition(&mut self, window: WindowId) {
        if let Some(part) = self.own::<ConversationScope>().window(window) {
            part.composing = None;
        }
    }

    /// What the input method had to say of a composition that ended was said.
    fn settle_composition(&mut self, window: WindowId) {
        if let Some(part) = self.own::<ConversationScope>().window(window) {
            part.composing.take_if(|open| open.text.is_empty());
        }
    }

    /// Progress of a transcript that is made for a draft.
    pub(super) fn transcript_progressed(
        &mut self,
        prefetch: PrefetchKey,
        state: TranscriptPrefetchState,
    ) -> Result<(), HostError> {
        self.conversation.session.apply(codepuppy_session::Command::TranscriptProgress { prefetch, state })?;
        self.kernel.redraw();
        Ok(())
    }

    /// The stream of the engine broke or came back. Returns the sessions that wait for their history now.
    pub(super) fn stream_moved(&mut self, change: codepuppy_session::Command) -> Vec<SessionId> {
        // Neither change can fail.
        self.conversation.session.apply(change).ok();
        self.kernel.redraw();
        let timelines = &self.conversation.snapshot().timelines;
        let waiting = timelines.iter().filter(|(_, timeline)| timeline.awaiting_snapshot());
        waiting.map(|(session, _)| session.clone()).collect()
    }

    /// The engine listed the past chats of `directory`.
    pub(super) fn chats_heard(&mut self, directory: CanonicalDirectory, chats: Vec<codepuppy_session::ListedChat>) {
        // Hearing of them cannot fail.
        self.conversation.session.apply(codepuppy_session::Command::ChatsListed { directory, chats }).ok();
    }

    /// The engine that runs asks the user something.
    pub(super) fn elicitation_asked(&mut self, prompt: ElicitationPrompt) {
        let generation = self.server.generation();
        self.kernel.redraw();
        // Taking a question cannot fail.
        self.conversation.session.apply(codepuppy_session::Command::ElicitationAsked { generation, prompt }).ok();
    }

    pub(super) fn elicitation_settled(&mut self, id: ElicitationRequestId, resolution: ElicitationResolution) {
        self.kernel.redraw();
        // Ending one that is not known changes nothing.
        self.conversation.session.apply(codepuppy_session::Command::ElicitationSettled { id, resolution }).ok();
    }

    /// Applies one event of the engine's live stream.
    pub(super) fn live_event(&mut self, session: SessionId, event: LiveEvent) -> LiveOutcome {
        self.windows.redraw_chat(&session);
        let turn = TurnChange::of(&event);
        let name = self.conversation.snapshot().chat_name(&session);
        let outcome = self.conversation.session.apply_live_event(session.clone(), event);
        self.show_new_name(&session, name.as_deref());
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

    /// Every window lists the chats of its folder by name. When `session` is not named `before` any more, those
    /// in its folder show that.
    fn show_new_name(&mut self, session: &SessionId, before: Option<&str>) {
        let known = self.conversation.snapshot();
        if known.chat_name(session).as_deref() != before
            && let Some(chat) = known.chats.get(session)
        {
            self.windows.redraw_folder(&chat.directory);
        }
    }

    /// Merges the history the engine returned for `session`. The end or the start of a turn may be
    /// among what the stream missed, so the turn is taken from the merged timeline.
    pub(super) fn history_arrived(
        &mut self,
        session: SessionId,
        snapshot: HistorySnapshot,
    ) -> Result<MergeReport, HostError> {
        self.windows.redraw_chat(&session);
        let generation = snapshot.generation;
        let name = self.conversation.snapshot().chat_name(&session);
        let report = self.conversation.session.apply_history(session.clone(), snapshot)?;
        self.show_new_name(&session, name.as_deref());
        let timeline = self.conversation.snapshot().timelines.get(&session);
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
            self.conversation.keep_control(control, result);
            self.kernel.redraw();
            return Ok(result?);
        }
        if let Some(engine) = self.server.engine().cloned() {
            // Nothing reached the engine.
            return self.submit(control_job(engine, window, control.clone())).map_err(|busy| {
                self.conversation.keep_control(control, Err(ControlFailure::EngineOffline));
                self.kernel.redraw();
                busy.into()
            });
        }
        let result = match self.server.control() {
            Some(engine) => engine.control(&control),
            None => Err(ControlFailure::EngineOffline),
        };
        self.conversation.keep_control(control, result);
        self.kernel.redraw();
        Ok(result?)
    }

    /// Whether the engine can be asked about a running turn now. The session domain asks once per
    /// turn, so it is only told when the question can leave. One that `stops` a turn finds a place even
    /// while the lane is full of others.
    fn control_ready(&self, stops: bool) -> Result<(), HostError> {
        if !self.engine_reachable() {
            return Err(ControlFailure::EngineOffline.into());
        }
        if self.server.engine().is_some() {
            if stops { self.kernel.lanes.control.has_kept_room() } else { self.kernel.lanes.control.has_room() }?;
        }
        Ok(())
    }

    /// What is dropped on `window` now is for.
    pub(super) fn drop_target(&self, window: WindowId) -> DropTarget {
        DropTarget {
            draft: self.draft_key(window),
            account_epoch: self.fence().account_epoch,
            started: self.conversation.became.len(),
        }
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
        // Without a folder open they were dropped on no chat, and it is the first one the window has.
        let asked = target.draft.as_ref().map(|asked| self.conversation.became_since(asked, target.started));
        let key = asked.or_else(|| shown.clone());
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
        let mut own = self.own::<ConversationScope>();
        let folder = own.chat(window).map(|chat| chat.directory.clone()).ok_or(HostError::NoWorkspace)?;
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        let typed = std::mem::take(&mut part.attachment_input);
        let path: PathBuf = Path::new(folder.as_str()).join(typed.trim());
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
        let draft = self.conversation.snapshot().drafts.get(&key);
        let added = !draft.is_some_and(|draft| draft.attachments.iter().any(|held| held.url == url));
        let reading = ReadingFile { window, key: key.clone(), url, typed, added };
        self.kernel.redraw();
        self.conversation.session.apply(codepuppy_session::Command::AttachUnread { key, attachment })?;

        let (asked, unread) = (reading.clone(), reading.clone());
        let read = move || -> Settle<ConversationScope> {
            let read = read_attachment(&path, media);
            Box::new(move |own, _, effects| {
                own.attachment_read(&asked, read, effects);
                None
            })
        };
        let read = Job::on(LaneName::Folder, read).asked_in(window).within(&[Scope::Account]);
        let read = read.if_lost(move |own, _, effects| {
            own.attachment_refused(&unread, effects);
        });
        self.submit(read).map_err(|busy| {
            self.with_own::<ConversationScope, _>(|own, effects| own.attachment_refused(&reading, effects)).1.ok();
            busy.into()
        })
    }

    /// Takes the attachment at `index` off `window`'s draft. A transcript nothing else needs ends.
    fn remove_attachment(&mut self, window: WindowId, index: usize) -> Result<(), HostError> {
        let key = self.draft_key(window).ok_or(HostError::NoWorkspace)?;
        let draft = self.conversation.snapshot().drafts.get(&key);
        let Some(url) = draft.and_then(|draft| draft.attachments.get(index)).map(|held| held.url.clone()) else {
            return Ok(());
        };
        self.kernel.redraw();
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
            && !self.server.is_awaited(session);
        if shown || self.server.engine().is_none() {
            return Ok(());
        }
        if self.engine_reachable() {
            self.read_for(window, session.clone());
            return Ok(());
        }
        let owner = LeaseOwner::Session { id: session.clone() };
        self.start_engine_for(window, owner, "conversation.open", Wanted::History(session.clone()))
    }

    pub(super) fn conversation_props(
        &self,
        window: WindowId,
        state: &WindowState,
        settings: &SettingsSnapshot,
    ) -> feature_conversation::ViewProps {
        let (key, part) = (self.draft_key(window), state.parts.conversation());
        let session = state.chat.as_ref().and_then(|chat| chat.session.as_ref());
        let approval = self.approvals.view().shown_in(state);
        let snapshot = self.conversation.snapshot();
        // The committed preference: an edit applies once it landed.
        let general = ui_value(settings).general;
        let show_reasoning = general.show_reasoning_summaries;
        let preedit = part.preedit(key.as_ref()).map(str::to_owned);
        let mut props = conversation_binding::props(snapshot, key.as_ref(), approval, preedit, show_reasoning);
        if self.waits_to_send(window) {
            props.submission = feature_conversation::SubmissionState::Held;
        }
        props.choosing_tier = part.choosing_tier;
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
        props.attachment_input.clone_from(&part.attachment_input);
        props.chats = self.past_chats(state);
        props.chats_loading = state.chat.as_ref().is_some_and(|chat| self.server.lists_chats_of(&chat.directory));
        props.chat_query = part.chat_search.clone().unwrap_or_default();
        // Where this window scrolled in this session: it outlives a switch to another page.
        if let Some(session) = session {
            let viewport = ViewportKey { window, session: session.clone() };
            let folds = conversation_binding::ToolCardFolds {
                shell_expanded: general.shell_tool_parts_expanded,
                edit_expanded: general.edit_tool_parts_expanded,
                turned: &part.turned_cards,
            };
            conversation_binding::show_rows(&mut props, snapshot, &viewport, folds);
        }
        props
    }

    /// Whether a message of the chat `window` shows waits to be sent.
    pub(super) fn waits_to_send(&self, window: WindowId) -> bool {
        self.draft_key(window).is_some_and(|key| self.conversation.waiting.iter().any(|send| send.key() == &key))
    }

    /// The past chats of the folder of a window that match what it searches for; `None` while it lists none.
    pub(super) fn past_chats(&self, state: &WindowState) -> Option<Vec<feature_conversation::ChatView>> {
        Some(self.chats_of(state, state.parts.conversation().chat_search()?))
    }

    /// The chats of the folder `state` is in that `query` leaves, the one used last first.
    pub(super) fn chats_of(&self, state: &WindowState, query: &str) -> Vec<feature_conversation::ChatView> {
        let untitled = codepuppy_ui::I18nCatalog::new(self.kernel.locale).text(Message::ConversationUntitled);
        let listed = |chat: &ChatSlot| {
            conversation_binding::past_chats(self.conversation.snapshot(), &chat.directory, query, untitled)
        };
        state.chat.as_ref().map(listed).unwrap_or_default()
    }

    /// The name of the chat `state` is in; `None` for a new one.
    pub(super) fn chat_title(&self, state: &WindowState) -> Option<String> {
        let session = state.chat.as_ref()?.session.as_ref()?;
        self.conversation.snapshot().chat_name(session)
    }

    /// The question `window` shows on its conversation page.
    pub(super) fn elicitation_in(&self, window: WindowId) -> Option<&Elicitation> {
        self.conversation.snapshot().elicitation_in(self.chat_session(window).as_ref())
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
        self.kernel.redraw();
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
        self.kernel.redraw();
        let engine = match (self.server.engine(), self.server.control()) {
            (Some(engine), _) => Arc::clone(engine) as Arc<dyn EngineControlPort>,
            (None, Some(engine)) => Arc::clone(engine),
            (None, None) => return self.reply_unsent(reply, ControlFailure::EngineOffline).map_or(Ok(()), Err),
        };
        let (unsent, unheard) = (reply.clone(), reply.clone());
        let tell = move || -> Settle<ConversationScope> {
            let result = engine.settle_elicitation(&reply);
            Box::new(move |own, _, effects| own.elicitation_replied(reply, result, effects))
        };
        let tell = Job::on(LaneName::Control, tell).asked_in(window).if_lost(move |own, _, effects| {
            own.elicitation_replied(unheard, Err(ControlFailure::Unconfirmed), effects);
        });
        self.submit(tell).map_err(|busy| {
            self.reply_unsent(unsent, ControlFailure::Unconfirmed);
            busy.into()
        })
    }

    /// No job took `reply` to the engine.
    fn reply_unsent(&mut self, reply: ElicitationReply, failure: ControlFailure) -> Option<HostError> {
        self.kernel.redraw();
        let (said, done) =
            self.with_own::<ConversationScope, _>(|own, effects| own.elicitation_replied(reply, Err(failure), effects));
        said.or(done.err())
    }
}

/// `control` for the engine. What a transcript needs may start the engine first, as a prompt may, and is
/// withdrawn after it. A stop gets through while the lane is full of other requests, and there is one of it
/// for each turn that runs.
fn control_job(engine: Arc<LazyEngine>, window: Option<WindowId>, control: EngineControl) -> Job<ConversationScope> {
    let (lane, stops) = match control {
        EngineControl::StartTranscript { .. } | EngineControl::CancelTranscript { .. } => (LaneName::Prompt, false),
        EngineControl::Interrupt { .. } => (LaneName::Control, true),
        EngineControl::SetDelivery { .. } | EngineControl::CancelQueued { .. } => (LaneName::Control, false),
    };
    let unheard = control.clone();
    let ask = move || -> Settle<ConversationScope> {
        let result = engine.control(&control);
        Box::new(move |own, _, effects| own.control_ended(control, result, effects))
    };
    let ask = Job::on(lane, ask).asked_in(window).if_lost(move |own, _, effects| {
        own.control_ended(unheard, Err(ControlFailure::Unconfirmed), effects);
    });
    if stops { ask.in_a_kept_place() } else { ask }
}

impl DesktopHost {
    /// `window` is polled: the events before that were handed over together.
    pub(crate) fn settle_composition(&self, window: WindowId) {
        self.core.borrow_mut().settle_composition(window);
    }

    /// The input method writes `text`: into the draft it was composed in, or into the one of now when nothing was.
    pub(super) fn write_composed(&self, window: WindowId, text: &str) {
        let mut core = self.core.borrow_mut();
        core.mark(StartupMilestone::InputReady);
        let composed = core.own::<ConversationScope>().window(window).and_then(|part| part.composing.take());
        if let Some(key) = composed.and_then(|composed| composed.of).or_else(|| core.draft_key(window)) {
            // A refused edit leaves the draft as it was.
            core.append_draft(&key, text).ok();
        }
    }

    /// A press on the conversation page.
    pub fn conversation_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let (scroll, action) = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let mut props = core.conversation_props(window, state, &core.settings.shared_snapshot());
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
        let page = core.conversation_props(window, state, &core.settings.shared_snapshot());
        let anchor = conversation_binding::anchor_after(&page, core.conversation.snapshot(), &session, scroll);
        let viewport = ViewportKey { window, session };
        core.conversation.session.apply(codepuppy_session::Command::SetScrollAnchor { viewport, anchor })?;
        core.windows.redraw(window);
        Ok(())
    }

    /// Forwards a conversation page action. Drafts and sends go the same way as on the models
    /// page; stop and steer go through the session domain, whose effects reach the engine.
    pub fn conversation_action(&self, window: WindowId, action: ConversationAction) -> Result<(), HostError> {
        let models_action = match action {
            ConversationAction::EditDraft(text) => {
                let mut core = self.core.borrow_mut();
                let key = core.draft_key(window).ok_or(HostError::NoWorkspace)?;
                core.windows.redraw(window);
                return core.write_draft(key, text);
            }
            ConversationAction::Send => ModelsAction::Send,
            ConversationAction::SendWith(delivery) => ModelsAction::SendWith(delivery),
            ConversationAction::ReconcileNow => ModelsAction::Reconcile,
            ConversationAction::Stop => {
                let mut core = self.core.borrow_mut();
                let key = core.draft_key(window);
                let is_taken_back = core.take_back_sends(|of| Some(of) == key.as_ref());
                let running = |session: &SessionId| {
                    let held = core.conversation.snapshot().timeline(session);
                    held.is_some_and(|held| matches!(held.status(), ExecutionStatus::Running { .. }))
                };
                let session = core.chat_session(window);
                if is_taken_back && !session.as_ref().is_some_and(running) {
                    return Ok(());
                }
                let session = session.ok_or(HostError::NoChatSession)?;
                // Whether or not an engine still answers.
                core.stop_computer_use();
                core.control_ready(true)?;
                core.mark(StartupMilestone::InputReady);
                core.kernel.redraw();
                core.conversation.session.apply(codepuppy_session::Command::RequestStop { session })?;
                return core.drain_session_effects(Some(window));
            }
            ConversationAction::SteerQueued(item) => {
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                core.control_ready(false)?;
                core.kernel.redraw();
                core.conversation.session.apply(codepuppy_session::Command::RequestSteer { session, item })?;
                return core.drain_session_effects(Some(window));
            }
            ConversationAction::CancelQueued(item) => {
                // The engine owns the queue; its inbox event takes the item off the timeline.
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                core.kernel.redraw();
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
                let mut own = core.own::<ConversationScope>();
                let part = own.window(window).ok_or(HostError::UnknownWindow)?;
                part.choosing_tier = !part.choosing_tier;
                core.windows.redraw(window);
                return Ok(());
            }
            ConversationAction::SelectTier(tier) => return self.select_tier(window, tier),
            ConversationAction::ToggleChats => {
                let mut core = self.core.borrow_mut();
                let mut own = core.own::<ConversationScope>();
                let part = own.window(window).ok_or(HostError::UnknownWindow)?;
                let opens = part.chat_search.is_none();
                part.chat_search = opens.then(String::new);
                core.windows.redraw(window);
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
            ConversationAction::ToggleToolCard(card) => {
                let mut core = self.core.borrow_mut();
                let mut own = core.own::<ConversationScope>();
                let part = own.window(window).ok_or(HostError::UnknownWindow)?;
                if !part.turned_cards.remove(&card) {
                    part.turned_cards.insert(card);
                }
                core.windows.redraw(window);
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
        if let Some(part) = core.own::<ConversationScope>().window(window) {
            part.choosing_tier = false;
        }
        core.windows.redraw(window);
        Ok(())
    }

    /// Shows the chat `session` in `window`, or a new one, and closes the list it was picked from. What was
    /// typed and attached in either chat stays with it, and so does where the window scrolled.
    fn go_to_chat(&self, window: WindowId, session: Option<SessionId>) -> Result<(), HostError> {
        if let Some(part) = self.core.borrow_mut().own::<ConversationScope>().window(window) {
            part.chat_search = None;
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
        core.kernel.redraw();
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
        core.kernel.redraw();
        // Marking the stream down cannot fail.
        core.conversation.session.apply(codepuppy_session::Command::StreamDisconnected).ok();
    }

    /// The event stream is back under `generation`.
    pub fn session_stream_reconnected(&self, generation: EngineGeneration) {
        let mut core = self.core.borrow_mut();
        if let Some(engine) = core.server.engine() {
            engine.generation_seen(generation);
        }
        core.advance_engine_generation(generation);
        core.kernel.redraw();
        core.conversation.session.apply(codepuppy_session::Command::StreamReconnected { generation }).ok();
    }

    /// The tool bindings the host verified; only these keep a first-party authority (#587).
    pub fn set_trusted_tool_bindings(&self, bindings: TrustedBindingSet) {
        let mut core = self.core.borrow_mut();
        core.kernel.redraw();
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
        core.kernel.redraw();
        core.conversation.session.apply(codepuppy_session::Command::AttachToDraft { key, attachment, content })?;
        core.drain_session_effects(Some(window))
    }

    /// Progress of a transcript the engine is producing.
    pub fn transcript_progress(&self, prefetch: PrefetchKey, state: TranscriptPrefetchState) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        core.kernel.redraw();
        core.transcript_progressed(prefetch, state)
    }
}
