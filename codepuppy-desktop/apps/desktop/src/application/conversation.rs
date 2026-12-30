//! Conversation use cases: the timeline, stop and steer, engine events and attachments.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use codepuppy_cloud::video_archive::MAX_CLIP_BYTES;
use codepuppy_contracts::entities::{ElicitationRequestId, PartId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::session::{ElicitationFieldKind, ElicitationPrompt, ElicitationResolution};
use codepuppy_permissions::fingerprint::ApprovalFacts;
use codepuppy_platform::fs_identity::{ContainmentError, directory_identity, file_revision, resolve_contained_file};
use codepuppy_preview::{LargePicture, ShownFiles};
use codepuppy_session::composer::{Asked, FolderOffers};
use codepuppy_session::record::RecordFormat;
use codepuppy_session::timeline::{ExecutionStatus, TimelineEvent};
use codepuppy_session::tool_display::{ToolDisplaySnapshotV1, ToolProvenance};
use codepuppy_session::{
    CheckpointDropReason, Elicitation, ElicitationEdit, ElicitationReply, ElicitationVerdict, FileReaders, FileRefusal,
    FileVersion, MAX_ATTACHMENT_BYTES, RefusedFile, SendNow, SendWaits, StartedChat, SubmissionRecord, UnsentTexts,
    classify_attachment,
};
use codepuppy_ui::Message;
use feature_account::AccountRead;

use self::composer::ComposerList;
use self::files::{FileCheck, clip_at, is_clip, name_of};
pub(crate) use self::inspect::Export;
use self::inspect::{ChatInfo, ChatUsages};
use self::sending::HostSend;
use super::engine_events::{EngineEffect, TurnChange, Wanted};
use super::use_cases::HostEffect;
use super::*;
use crate::bindings::{chat_installs, connector_sign_in};
use crate::composition::engine::EngineDemand;
use crate::shell::{DropTarget, SystemAsk};
use crate::windows::PageTextField;

mod comments;
mod composer;
mod files;
mod inspect;
mod looks;
mod page;
mod pictures;
mod plugins;
mod sending;
mod unsent;

use sending::WayOut;

/// The conversations: drafts, timelines and submissions keyed by window, workspace and session.
pub(super) struct ConversationScope {
    session: SessionService,
    /// What was typed and not sent, as this computer keeps it.
    kept: codepuppy_storage::Kept<UnsentTexts>,
    /// The tool bindings the host last verified; they outlive a data clear.
    trusted: Option<TrustedBindingSet>,
    /// What the engine was asked about running turns, with what it answered.
    controls: Vec<(EngineControl, Result<(), ControlFailure>)>,
    /// Per-message host startup/model state for active [`codepuppy_session::OutgoingRecord`]s.
    host_sends: BTreeMap<MessageId, HostSend>,
    /// What each folder has for a message to name, as the engine said last.
    offers: BTreeMap<CanonicalDirectory, FolderOffers>,
    usages: ChatUsages,
    /// What the files on the pages look like, and where their readers stand.
    files: ShownFiles,
    readers: FileReaders,
    /// The pictures that windows show in chats.
    pictures: codepuppy_preview::PictureShelf,
    /// Why the last send of a chat went nowhere, until it is read there or the chat sends again.
    unsent: BTreeMap<DraftKey, Unsent>,
    /// Why the last send of a chat with no open window went nowhere; shown once any window opens that chat.
    unsent_by_session: BTreeMap<SessionId, Unsent>,
    /// The new chats that became sessions in this run, in that order.
    became: Vec<StartedChat>,
    /// What chats that are gone still call is to be stopped like this, as long as the engine was not told.
    stops: VecDeque<(SessionId, EngineControl)>,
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
    usages: ChatUsages,
    unsent: BTreeMap<DraftKey, Unsent>,
    unsent_by_session: BTreeMap<SessionId, Unsent>,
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
    /// The tool cards this window opened.
    opened_cards: BTreeSet<PartId>,
    /// The list over the composer.
    list: ComposerList,
    /// The user wants to choose files for this chat in the dialog of the system.
    chooses_files: Option<DropTarget>,
    /// The chat whose context the window looks into.
    context_of: Option<SessionId>,
    /// The figures of a chat the window looks at.
    info: Option<ChatInfo>,
    /// A chat that is written out once the user said where to.
    exports: Option<Export>,
    /// The address of a page the user wants to see.
    opens: Option<String>,
    /// The picture the window looks at large.
    looks_at: Option<LargePicture>,
    /// The form the user wanted to send before everything was in it.
    unfilled: Option<ElicitationRequestId>,
}

/// A composition of the input method.
#[derive(Default)]
struct Composition {
    /// The draft it was begun in, whatever chat the window goes to; `None` without a folder open.
    of: Option<DraftKey>,
    /// The key of the box it was begun at.
    at: &'static str,
    /// The system was told to end it.
    ends: bool,
    /// Empty once it ended: what it comes to is said with that, before the window is polled again.
    text: String,
}

impl WindowPart for ConversationWindow {
    /// How a composition that was open goes on is said by the input method.
    fn take_back(&mut self, left: Self, _: bool) {
        put_back(&mut self.attachment_input, left.attachment_input);
        self.choosing_tier |= left.choosing_tier;
        self.chat_search = self.chat_search.take().or(left.chat_search);
        self.opened_cards.extend(left.opened_cards);
        self.list.take_back(left.list);
        self.chooses_files = self.chooses_files.take().or(left.chooses_files);
        self.context_of = self.context_of.take().or(left.context_of);
        self.info = self.info.take().or(left.info.and_then(ChatInfo::again));
        self.exports = self.exports.take().or(left.exports);
        self.opens = self.opens.take().or(left.opens);
        self.looks_at = self.looks_at.take().or(left.looks_at);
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

    /// The key of the box something is composed at for a draft.
    pub(crate) fn composed_at(&self) -> Option<&'static str> {
        self.composing.as_ref().filter(|open| !open.text.is_empty()).map(|open| open.at)
    }

    pub(crate) fn chat_search(&self) -> Option<&str> {
        self.chat_search.as_deref()
    }
}

/// What the conversations do for others, and for their own receipts.
pub(super) enum ConversationEffect {
    /// The engine admitted a prompt.
    Admitted,
    /// Nobody will look for this prompt any more: its window is closed.
    GiveUp(MessageId),
    /// The session domain has work for the engine that no press waits for.
    Drain,
    /// A message of the chat `key` was refused, and its draft holds another one by now.
    Refused { key: DraftKey, error: HostError },
    /// What an earlier run kept of what was typed and not sent is there.
    UnsentRead,
    /// A search for files is over, and more may have been typed since.
    LookForFiles(WindowId),
    /// A picture that was not here may be by now.
    LookForPictures,
    /// A message of a chat is edited: the files that went along with it are attached again.
    AttachedAgain(SessionId),
    /// More happened in a chat while the engine said how full it is.
    UsageDue(SessionId),
    /// An outgoing step finished on a background lane; pump the pure outgoing driver again.
    PumpOutgoing,
    /// This press of the extensions is over, which the messages behind it wait for.
    ChangeEnded(u64),
}

/// A file that was attached and is being read.
#[derive(Clone)]
struct ReadingFile {
    window: WindowId,
    key: DraftKey,
    url: String,
    name: String,
    /// The path for the field to show again when the file cannot be read; empty for none.
    typed: String,
    /// Attaching it put the file into the draft; it was not there before.
    added: bool,
}

/// Reads the revision of the file at `path`: its content digest when the application reads it
/// anyway, otherwise length + modification time + file identity; `None` for a folder. An error
/// when what is there does not go along with a message.
fn read_attachment(check: &FileCheck, path: &Path, media: bool) -> Result<Option<Sha256Digest>, FileRefusal> {
    check.look_at(path, !media)?;
    if directory_identity(path).is_ok() {
        return Ok(None);
    }
    let digest_up_to = if media { MAX_CLIP_BYTES } else { MAX_ATTACHMENT_BYTES };
    let digest = file_revision(path, digest_up_to).map_err(|_| FileRefusal::Unread)?;
    Ok(Some(digest))
}

impl ConversationScope {
    pub(super) fn snapshot(&self) -> &SessionSnapshot {
        self.session.snapshot()
    }

    /// Whose the tool is that a request of `facts` is about: see [`SessionService::whose`].
    pub(super) fn whose(
        &self,
        card: Option<&ToolDisplaySnapshotV1>,
        facts: &ApprovalFacts,
        stated: &serde_json::Value,
    ) -> ToolProvenance {
        self.session.whose(card, (facts.origin, &facts.canonical_tool_id), stated)
    }

    pub(super) fn wake_outgoing_backoff(&mut self, queue_only: bool) {
        self.session.wake_outgoing_backoff_if(queue_only);
    }

    /// Whether a message waits for the engine to start.
    pub(super) fn is_starting(&self) -> bool {
        self.host_sends.values().any(HostSend::waits_for_engine)
    }

    /// How many messages wait here to leave for an engine.
    pub(super) fn waiting(&self) -> usize {
        self.session.snapshot().outgoing.values().filter(|rec| rec.place.is_here() && !rec.is_backing_off()).count()
    }

    /// Why the last send of the chat `key` went nowhere.
    pub(super) fn unsent(&self, key: &DraftKey) -> Option<&Unsent> {
        self.unsent.get(key).or_else(|| key.session.as_ref().and_then(|session| self.unsent_by_session.get(session)))
    }

    /// The user read why the last send of the chat `key` went nowhere.
    pub(super) fn unsent_read(&mut self, key: &DraftKey) {
        self.unsent.remove(key);
        if let Some(session) = &key.session {
            self.unsent_by_session.remove(session);
        }
    }

    /// What `asked` is by now, when `before` new chats had become sessions as it was asked: the session the new
    /// chat of that slot became next, or what it was.
    fn became_since(&self, asked: &DraftKey, before: usize) -> DraftKey {
        let since = self.became.get(before..).unwrap_or_default();
        let session = since.iter().find(|started| started.slot == *asked).map(|started| started.session.clone());
        DraftKey { session: session.or_else(|| asked.session.clone()), ..asked.clone() }
    }

    /// Whether an engine is taken to run a turn of any chat.
    pub(super) fn runs_a_turn(&self) -> bool {
        self.session.snapshot().timelines.values().any(SessionTimeline::is_at_work)
    }

    /// Whether the chat `session` began here and the engine did not get it yet: it does with the first message it
    /// takes there.
    fn is_yet_to_begin(&self, session: &SessionId) -> bool {
        let snapshot = self.session.snapshot();
        let is_first = |sent: &SubmissionRecord| {
            sent.key.session.is_none() && sent.submission.session_id.as_ref() == Some(session)
        };
        let began_here = self.became.iter().any(|started| &started.session == session)
            || snapshot.submissions.values().any(is_first);
        began_here && !snapshot.admitted.contains_key(session) && snapshot.timeline(session).is_none()
    }

    /// The press `change` of the extensions was taken. What is sent after it waits for its
    /// [end](ConversationEffect::ChangeEnded).
    pub(super) fn change_begins(&mut self, change: u64) {
        self.session.change_begins(change);
    }

    /// The data root was emptied, and the sessions with it.
    pub(super) fn chats_erased(&mut self) {
        self.became.clear();
    }

    /// The data root is emptied: drafts, timelines, submissions and scroll positions all go. What was
    /// written for new chats stays when it was `written_since`: it is of no chat that goes. Returns all there
    /// was.
    pub(super) fn cleared(&mut self, written_since: bool) -> LeftChats {
        let usages = self.usages.forget();
        let unsent = self.unsent.clone();
        let unsent_by_session = std::mem::take(&mut self.unsent_by_session);
        self.unsent.retain(|key, _| written_since && key.session.is_none());
        let mut before = std::mem::replace(&mut self.session, SessionService::new());
        // There are none left, which nobody has to be asked for.
        self.session.apply(codepuppy_session::Command::ChatsListed(codepuppy_session::ChatListing::default())).ok();
        if let Some(bindings) = self.trusted.clone() {
            self.session.apply(codepuppy_session::Command::SetTrustedToolBindings { bindings }).ok();
        }
        self.kept.is_emptied();
        self.session.apply(codepuppy_session::Command::UnsentRead { texts: UnsentTexts::default() }).ok();
        self.session.goes_on_since_clear(&mut before, written_since);
        self.host_sends.retain(|id, _| self.session.snapshot().outgoing.contains_key(id));
        LeftChats { session: before, usages, unsent, unsent_by_session }
    }

    /// The data root was not emptied after all: the chats are those of `before` again, with what was written,
    /// attached and chosen since.
    pub(super) fn returned(&mut self, before: LeftChats) {
        let LeftChats { session, usages, mut unsent, mut unsent_by_session } = before;
        self.usages.take_back(usages);
        unsent.append(&mut self.unsent);
        self.unsent = unsent;
        unsent_by_session.append(&mut self.unsent_by_session);
        self.unsent_by_session = unsent_by_session;
        let since = std::mem::replace(&mut self.session, session);
        self.session.go_on_after(since);
        self.kept.is_uncertain();
    }

    /// Keeps the outcome of `control`. A transcript nobody makes has failed: its file is sent as it is.
    fn keep_control(&mut self, control: EngineControl, result: Result<(), ControlFailure>) {
        if let EngineControl::Revert { session, .. } | EngineControl::Unrevert { session } = &control {
            let answered = codepuppy_session::Command::CheckpointAnswered { session: session.clone(), result };
            // Hearing back cannot fail.
            self.session.apply(answered).ok();
        }
        if let (EngineControl::StartTranscript { key, .. }, Err(failure)) = (&control, result) {
            let state = TranscriptPrefetchState::Failed { reason: failure.to_string() };
            // Progress of a transcript no draft holds any more changes nothing.
            self.session.apply(codepuppy_session::Command::TranscriptProgress { prefetch: key.clone(), state }).ok();
        }
        if let EngineControl::SendNow(request) = &control {
            let answered = codepuppy_session::Command::SendNowAnswered { request: request.clone(), result };
            // Hearing back cannot fail.
            self.session.apply(answered).ok();
        }
        if let EngineControl::Compact { session, tier, .. } = &control {
            let answered =
                codepuppy_session::Command::CompactAnswered { session: session.clone(), tier: *tier, result };
            // Hearing back cannot fail.
            self.session.apply(answered).ok();
        }
        self.session.turn_answered(&control, result);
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
        // A message that goes to the next engine by itself is asked for there.
        let moves = |now: &SendNow| result.is_err() && self.session.snapshot().is_moving(&now.item);
        let moves = matches!(&control, EngineControl::SendNow(now) if moves(now));
        if !moves
            && let (
                Err(_),
                EngineControl::Interrupt { session, .. }
                | EngineControl::StopCommand { session, .. }
                | EngineControl::SendNow(SendNow { session, .. })
                | EngineControl::CancelQueued { session, .. }
                | EngineControl::Revert { session, .. }
                | EngineControl::Unrevert { session },
            ) = (result, &control)
        {
            let helpers = self.session.snapshot().helpers_at_work(session).map(|helper| &helper.session);
            for session in helpers.chain([session]) {
                effects.raise(EngineEffect::ReadAgain(session.clone()));
            }
        }
        let is_revert = matches!(&control, EngineControl::Revert { .. });
        let told = match (&control, result) {
            // The attachment itself says that it has no transcript; it can be sent all the same.
            (EngineControl::StartTranscript { .. } | EngineControl::CancelTranscript { .. }, _) => None,
            // Revert failures and waiting drops are reported from `take_checkpoint_notices` below.
            (EngineControl::Revert { .. }, _) => None,
            (EngineControl::Compact { .. }, Err(_)) => Some(HostError::OperationRefused(Message::ContextCompactFailed)),
            _ if moves => None,
            _ => result.err().map(HostError::from),
        };
        if let (EngineControl::Revert { session, .. }, Ok(())) = (&control, result) {
            effects.raise(ConversationEffect::AttachedAgain(session.clone()));
        }
        if control.goes_on_in().is_some() {
            // What was pressed behind it in its chat.
            effects.look_again(ConversationEffect::PumpOutgoing);
        }
        self.keep_control(control, result);
        if is_revert {
            self.tell_of_checkpoints(effects);
        } else {
            self.session.take_checkpoint_notices();
        }
        told
    }

    /// Tells the asking window whenever a waiting go-back wish failed or was dropped.
    pub(super) fn tell_of_checkpoints(&mut self, effects: &mut Effects) {
        for notice in self.session.take_checkpoint_notices() {
            effects
                .raise(HostEffect::Tell { window: notice.key.window, error: checkpoint_notice_error(notice.reason) });
        }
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

    /// The text of the draft of `key`.
    pub(super) fn message_written(&self, key: &DraftKey) -> &str {
        self.snapshot().drafts.get(key).map_or("", |draft| draft.text.as_str())
    }

    /// Whether the chat of `key` has anything to send: a text, a file or a comment.
    pub(super) fn has_a_draft(&self, key: &DraftKey) -> bool {
        let snapshot = self.snapshot();
        let is_written = snapshot.drafts.get(key).is_some_and(codepuppy_session::Draft::says_something);
        is_written || !snapshot.comments_of(key).is_empty()
    }

    /// What a message of the chat of `key` calls while it is on its way.
    fn call_of(&self, key: &DraftKey) -> Option<&SubmissionRecord> {
        let snapshot = self.snapshot();
        snapshot.call_in(&snapshot.session_of(key)?)
    }

    /// The past chats of the folder of a window that match what it searches for, the one used last first; `None`
    /// while it lists none.
    fn past_chats(&self, state: &WindowState) -> Option<Vec<feature_conversation::ChatView>> {
        let query = state.parts.conversation().chat_search()?;
        let untitled = codepuppy_ui::I18nCatalog::new(state.summary.locale).text(Message::ConversationUntitled);
        let listed =
            |chat: &ChatSlot| conversation_binding::past_chats(self.snapshot(), &chat.directory, query, untitled);
        Some(state.chat.as_ref().map(listed).unwrap_or_default())
    }

    /// The question a window in `chat` shows on its conversation page.
    pub(super) fn elicitation_of(&self, chat: Option<&ChatSlot>) -> Option<&Elicitation> {
        self.snapshot().elicitation_in(chat.and_then(|chat| chat.session.as_ref()))
    }

    /// The text field of the question on the page of a window that is keyed `key`, with its text.
    pub(super) fn elicitation_text(&self, state: &WindowState, key: &str) -> Option<(PageTextField, String)> {
        let field = feature_conversation::elicitation_field(key).filter(|_| state.shows(Surface::Conversation))?;
        let asked = self.elicitation_of(state.chat.as_ref()).filter(|asked| asked.is_open())?;
        let (_, asked_for) = asked.active().into_iter().find(|(index, _)| *index == field)?;
        Some((PageTextField::Elicitation(field), asked.typed(&asked_for.key).to_owned()))
    }

    /// The question on the page of a window the field keyed `key` is of.
    pub(super) fn question_at(&self, state: &WindowState, key: &str) -> Option<ElicitationRequestId> {
        self.elicitation_text(state, key)?;
        Some(self.elicitation_of(state.chat.as_ref())?.prompt.id.clone())
    }

    /// The question a press in a window is about: the one it shows, unless its last frame drew another.
    fn pressed_elicitation(&self, state: &WindowState) -> Option<ElicitationRequestId> {
        let shown = self.elicitation_of(state.chat.as_ref())?.prompt.id.clone();
        let is_pressed = state.presented.is_none() || state.pressed(|drawn| drawn.elicitation.as_ref()) == Some(&shown);
        is_pressed.then_some(shown)
    }

    /// The page that the field `field` of the question a press in a window is about points to.
    fn pressed_page(&self, state: &WindowState, field: usize) -> Option<String> {
        self.pressed_elicitation(state)?;
        match &self.elicitation_of(state.chat.as_ref())?.prompt.fields.get(field)?.kind {
            ElicitationFieldKind::External { url } => Some(url.clone()),
            _ => None,
        }
    }

    /// Replaces the text of the draft of `key`.
    pub(super) fn write_draft(&mut self, key: DraftKey, text: String) -> Result<(), HostError> {
        self.session.apply(codepuppy_session::Command::EditDraft { key, text })?;
        Ok(())
    }

    /// Adds `typed` to the draft of `key`.
    pub(super) fn append_draft(&mut self, key: &DraftKey, typed: &str) -> Result<(), HostError> {
        self.session.apply(codepuppy_session::Command::AppendToDraft { key: key.clone(), typed: typed.to_owned() })?;
        Ok(())
    }

    pub(super) fn delete_backward(&mut self, key: &DraftKey) -> Result<(), HostError> {
        self.session.apply(codepuppy_session::Command::DeleteBackward { key: key.clone() })?;
        Ok(())
    }

    /// The chat of `key` goes on with `pick`.
    pub(super) fn pick_for_chat(&mut self, key: DraftKey, pick: codepuppy_session::ModelPick) {
        // A pick only replaces the one before; it cannot fail.
        self.session.apply(codepuppy_session::Command::PickModel { key, pick }).ok();
    }

    /// Throws away every draft `window` composed.
    pub(super) fn discard_drafts(&mut self, window: WindowId) {
        // Discarding drafts cannot fail.
        self.session.apply(codepuppy_session::Command::WindowClosed { window }).ok();
        self.unsent.retain(|key, _| key.window != window);
    }

    /// The engine listed its projects and chats.
    pub(super) fn chats_heard(&mut self, listing: codepuppy_session::ChatListing) {
        // Hearing of them cannot fail.
        self.session.apply(codepuppy_session::Command::ChatsListed(listing)).ok();
    }
}

impl Own<'_, ConversationScope> {
    /// The draft of the chat `window` is in.
    fn draft_key(&self, window: WindowId) -> Option<DraftKey> {
        Some(self.chat(window)?.draft(window))
    }

    /// The new chat of `slot` is `session` from now on, with what is said of it and composed in it.
    fn chat_became(&mut self, slot: DraftKey, session: SessionId) {
        let key = DraftKey { session: Some(session.clone()), ..slot.clone() };
        let moved = if let Some(open) = self.window(slot.window).and_then(|part| part.composing.as_mut())
            && open.of.as_ref() == Some(&slot)
        {
            open.of = Some(key.clone());
            true
        } else {
            false
        };
        if moved {
            self.session.set_composing(&slot, false);
            self.session.set_composing(&key, true);
        }
        if let Some(why) = self.unsent.remove(&slot) {
            self.unsent.insert(key, why);
        }
        self.became.push(StartedChat { slot, session });
    }

    /// Why the last send of the chat `key` went nowhere, or that nothing stopped it. For a chat whose window
    /// closed, the reason is kept by session so it shows when any window opens that chat again.
    fn say_unsent(&mut self, key: DraftKey, why: Option<Unsent>) {
        match why {
            Some(why) if self.is_open(key.window) => {
                if let Some(session) = &key.session {
                    self.unsent_by_session.remove(session);
                }
                self.unsent.insert(key, why);
            }
            Some(why) => {
                self.unsent.remove(&key);
                if let Some(session) = key.session {
                    self.unsent_by_session.insert(session, why);
                }
            }
            None => {
                self.unsent.remove(&key);
                if let Some(session) = &key.session {
                    self.unsent_by_session.remove(session);
                }
            }
        }
    }

    /// The chat `session`, which the windows of `shown` have open, was to be summed up and is not.
    fn say_not_summed_up(&mut self, session: SessionId, shown: Vec<DraftKey>) {
        let why = || Unsent::Refused(HostError::OperationRefused(Message::ContextCompactFailed));
        if shown.is_empty() {
            self.unsent_by_session.insert(session, why());
        }
        self.unsent.extend(shown.into_iter().map(|key| (key, why())));
    }

    /// The file of an attachment was read. A file that cannot be read leaves the draft, and its
    /// path is back in the field.
    fn attachment_read(
        &mut self,
        file: &ReadingFile,
        read: Result<Option<FileVersion>, FileRefusal>,
        effects: &mut Effects,
    ) {
        match read {
            Ok(content) => {
                let (key, url) = (file.key.clone(), file.url.clone());
                // It may be another one by now.
                self.files.forget(&url);
                // Ending the read of a file no draft holds any more changes nothing.
                self.session.apply(codepuppy_session::Command::AttachmentRead { key, url, content }).ok();
                // The chip says when nobody makes its transcript.
                effects.look_again(ConversationEffect::Drain);
            }
            Err(why) => {
                if self.attachment_refused(file, effects) {
                    let error = HostError::FileRefused(RefusedFile { name: file.name.clone(), why });
                    effects.raise(HostEffect::Tell { window: file.window, error });
                }
            }
        }
    }

    /// Takes back an attached file: the draft and the field are as they were before it. Nothing
    /// is left to take back once the draft was sent or the file removed.
    fn attachment_refused(&mut self, file: &ReadingFile, effects: &mut Effects) -> bool {
        use codepuppy_session::Command as SessionCommand;
        let with_it = self.session.snapshot().media.reading_drafts(&file.key, &file.url);
        if with_it.is_empty() {
            return false;
        }
        let (asked, url) = (file.key.clone(), &file.url);
        let read = SessionCommand::AttachmentRead { key: asked, url: url.clone(), content: None };
        let taken_off = with_it.into_iter().filter(|_| file.added);
        let taken_off = taken_off.map(|key| SessionCommand::RemoveDraftAttachment { key, url: url.clone() });
        // None of them can fail.
        std::iter::once(read).chain(taken_off).for_each(|undone| drop(self.session.apply(undone)));
        effects.look_again(ConversationEffect::Drain);
        if let Some(part) = self.window(file.window)
            && part.attachment_input.is_empty()
        {
            part.attachment_input.clone_from(&file.typed);
        }
        true
    }

    /// `window` typed `text` as the path of a file to attach.
    pub(super) fn type_attachment(&mut self, window: WindowId, text: String) {
        if let Some(part) = self.window(window) {
            part.attachment_input = text;
        }
    }

    /// `window` typed `text` as its search of the past chats; a list closed since then takes nothing.
    pub(super) fn type_chat_search(&mut self, window: WindowId, text: String) {
        if let Some(query) = self.window(window).and_then(|part| part.chat_search.as_mut()) {
            *query = text;
        }
    }

    /// The input method composes `text` in `window`: what is open goes on in its draft, or another composition is
    /// begun in the draft of now.
    pub(super) fn compose_draft(&mut self, window: WindowId, text: String) {
        let now = self.draft_key(window);
        let is_chat = self.shows(window, Surface::Conversation);
        let at = if is_chat { feature_conversation::COMPOSER } else { feature_models::DRAFT_KEY };
        let Some((own, part)) = self.both(window) else { return };
        if part.composing.as_ref().is_none_or(|open| open.text.is_empty()) && !text.is_empty() {
            if let Some(old) = part.composing.take().and_then(|open| open.of) {
                own.session.set_composing(&old, false);
            }
            if let Some(key) = &now {
                own.session.set_composing(key, true);
            }
            part.composing = Some(Composition { of: now, at, ..Composition::default() });
        }
        if let Some(open) = part.composing.as_mut() {
            open.text = text;
        }
    }

    /// The input method composes for no draft of `window` any more.
    pub(super) fn drop_composition(&mut self, window: WindowId) {
        let dropped = self.window(window).and_then(|part| part.composing.take()).and_then(|open| open.of);
        if let Some(key) = dropped {
            self.session.set_composing(&key, false);
        }
    }

    /// Whether the box `window` composes at is of the draft `now` instead of the one it was begun in. Said once: the
    /// system is told then to end the composition, and what it had to say before it heard that is of the old draft.
    pub(super) fn ends_for(&mut self, window: WindowId, now: &DraftKey) -> bool {
        self.window(window).and_then(|part| part.composing.as_mut()).is_some_and(|open| {
            let is_other = !open.text.is_empty() && open.of.as_ref().is_some_and(|of| of != now);
            is_other && !std::mem::replace(&mut open.ends, true)
        })
    }

    /// Takes what `window` composes for a draft that the keyboard is not in `now`, with that draft.
    pub(super) fn leave_draft(&mut self, window: WindowId, now: Option<&DraftKey>) -> Option<(DraftKey, String)> {
        let is_left = |open: &mut Composition| {
            !open.text.is_empty() && open.of.as_ref().is_some_and(|of| open.ends || Some(of) != now)
        };
        let left = self.window(window)?.composing.take_if(is_left)?;
        if let Some(key) = &left.of {
            self.session.set_composing(key, false);
        }
        self.redraw(window);
        Some((left.of?, left.text))
    }

    /// What the input method had to say of a composition that ended was said.
    fn settle_composition(&mut self, window: WindowId) {
        let ended = self.window(window).and_then(|part| part.composing.take_if(|open| open.text.is_empty()));
        if let Some(key) = ended.and_then(|open| open.of) {
            self.session.set_composing(&key, false);
        }
    }

    /// The chat `window` wants to choose files for, once for every press.
    pub(super) fn take_choosing(&mut self, window: WindowId) -> Option<DropTarget> {
        self.window(window)?.chooses_files.take()
    }

    /// The page `address` is what the user of `window` wants to see.
    fn show_page(&mut self, window: WindowId, address: String) {
        if let Some(part) = self.window(window) {
            part.opens = Some(address);
        }
        self.redraw(window);
    }

    /// The address of the page the user wants to see, once for every press.
    pub(super) fn take_page(&mut self, window: WindowId) -> Option<String> {
        self.window(window)?.opens.take()
    }
}

impl HostCore {
    pub(super) fn conversation_effect(&mut self, effect: ConversationEffect) -> Result<(), HostError> {
        match effect {
            ConversationEffect::Admitted => self.prompt_admitted(),
            ConversationEffect::GiveUp(message) => self.give_up(&message),
            ConversationEffect::Drain => drop(self.drain_session_effects(None)),
            ConversationEffect::Refused { key, error } => {
                return self.with_own::<ConversationScope, _>(|own, effects| own.tell_of_send(key, error, effects)).1;
            }
            ConversationEffect::UnsentRead => self.unsent_texts_read(),
            ConversationEffect::LookForFiles(window) => {
                self.windows.redraw(window);
                self.look_for_files(window);
            }
            ConversationEffect::LookForPictures => self.own::<ConversationScope>().look_for_pictures_again(),
            ConversationEffect::AttachedAgain(session) => self.read_clips_again(&session),
            ConversationEffect::UsageDue(session) => self.usage_due(&session),
            ConversationEffect::PumpOutgoing => {
                self.follow_waiting_sends();
                self.drain_session_effects(None).ok();
            }
            ConversationEffect::ChangeEnded(change) => self.conversation.session.change_ended(change),
        }
        Ok(())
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
        let reconnected = matches!(change, codepuppy_session::Command::StreamReconnected { .. });
        // Neither change can fail.
        self.conversation.session.apply(change).ok();
        if reconnected {
            self.conversation.session.wake_outgoing_backoff();
        }
        self.with_own::<ConversationScope, _>(|own, effects| own.tell_of_checkpoints(effects)).1.ok();
        self.kernel.redraw();
        let timelines = &self.conversation.snapshot().timelines;
        let waiting = timelines.iter().filter(|(_, timeline)| timeline.awaiting_snapshot());
        waiting.map(|(session, _)| session.clone()).collect()
    }

    /// The chat `session` is called `name` from now on.
    pub(super) fn chat_renamed(&mut self, session: SessionId, name: String) {
        self.kernel.redraw();
        self.conversation.session.apply(codepuppy_session::Command::ChatRenamed { session, name }).ok();
    }

    /// The engine has a session that works for another one: what it does and asks for is that one's.
    pub(super) fn helper_found(&mut self, helper: codepuppy_session::Helper) {
        self.kernel.redraw();
        self.conversation.session.apply(codepuppy_session::Command::HelperFound(helper)).ok();
    }

    /// The engine does not have the chat `session` any more, or the user put it away. A window that shows it
    /// begins a new one, and what was typed in it goes when it is deleted.
    pub(super) fn chat_gone(&mut self, session: SessionId, is_deleted: bool) {
        for window in self.windows.ids() {
            if self.chat_session(window).as_ref() == Some(&session) {
                self.chat_becomes(window, None);
                self.own::<ConversationScope>().show_unsent(window);
            }
        }
        // Nobody can answer what a command of it waits for.
        if let Some(stop) = self.conversation.session.stop_call(&session) {
            self.conversation.stops.push_back((session.clone(), stop));
            self.stop_calls_of_gone_chats();
        }
        self.unlist_chat(session, is_deleted);
    }

    /// The engine that was asked for `session` has no such chat. One an earlier run was to begin never began then, which is
    /// returned, and what is of it is [in the new chat](Self::follow_never_begun). Every other one is gone.
    pub(super) fn chat_not_found(&mut self, session: &SessionId) -> bool {
        let never_began = self.conversation.session.chat_never_began(session);
        if never_began {
            self.follow_never_begun();
        } else {
            // Opening it put it into the list. The engine still has one that was put away, so nobody comes back to what was
            // typed in this one.
            self.unlist_chat(session.clone(), true);
        }
        never_began
    }

    /// An engine has none of the chats an earlier run was to begin, and what was sent and written there is of the next new
    /// one. A window that shows one is in its new chat with that, and any other new chat shows what no window has.
    pub(super) fn follow_never_begun(&mut self) {
        let chats = self.conversation.session.take_never_begun();
        if chats.is_empty() {
            return;
        }
        self.kernel.redraw();
        let shows_one = |window: &WindowId| self.chat_session(*window).is_some_and(|chat| chats.contains(&chat));
        let (there, others): (Vec<_>, Vec<_>) = self.windows.ids().into_iter().partition(shows_one);
        there.iter().for_each(|window| self.chat_becomes(*window, None));
        // Whoever wrote there goes on with it first.
        let mut own = self.own::<ConversationScope>();
        there.into_iter().chain(others).for_each(|window| own.show_unsent(window));
    }

    /// Has the engine end what the chats that are gone still call. What finds no place is told at the next look: there
    /// is no page any more to stop it on.
    pub(super) fn stop_calls_of_gone_chats(&mut self) {
        while let Some((session, stop)) = self.conversation.stops.pop_front() {
            if self.conversation.snapshot().call_in(&session).is_none() {
                continue;
            }
            let is_refused =
                self.stop_ready().is_err() || matches!(self.send_control(None, stop.clone()), Err(HostError::Busy(_)));
            if is_refused {
                return self.conversation.stops.push_front((session, stop));
            }
        }
    }

    /// Takes the chat `session` off the list of the chats, and with it what was typed in one that is deleted.
    pub(super) fn unlist_chat(&mut self, session: SessionId, is_deleted: bool) {
        self.kernel.redraw();
        self.conversation.session.apply(codepuppy_session::Command::ChatGone { session, is_deleted }).ok();
        self.with_own::<ConversationScope, _>(|own, effects| own.tell_of_checkpoints(effects)).1.ok();
    }

    /// Ends what a message of the chat `window` shows calls, if one is on its way.
    fn stop_call(&mut self, window: WindowId) -> Result<(), HostError> {
        let key = self.draft_key(window);
        let call = key.as_ref().and_then(|key| self.conversation.call_of(key));
        let session = call.and_then(|call| call.submission.session_id.clone());
        let Some(stop) = session.and_then(|session| self.conversation.session.stop_call(&session)) else {
            return Ok(());
        };
        self.stop_computer_use();
        self.kernel.redraw();
        self.send_control(Some(window), stop)
    }

    /// The engine says something of `session`: a chat whose first message is still on its way is there from now
    /// on, and its window shows it.
    pub(super) fn chat_has_begun(&mut self, session: &SessionId) {
        self.conversation.session.chat_has_begun(session);
        self.follow_started_chats();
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
        let timeline = self.conversation.snapshot().timeline(&session);
        // A history that was read meanwhile may have told of the end before.
        let is_news = match event.event {
            TimelineEvent::ExecutionIdle => timeline.is_some_and(SessionTimeline::is_at_work),
            TimelineEvent::ExecutionCutOff => timeline.is_some_and(SessionTimeline::is_running),
            _ => false,
        };
        let name = self.conversation.snapshot().chat_name(&session);
        let outcome = self.conversation.session.apply_live_event(session.clone(), event);
        self.show_new_name(&session, name.as_deref());
        // Only what the timeline took is news: a repeated or late event says nothing about the turn
        // that runs now.
        if let (LiveOutcome::Applied, Some(turn)) = (outcome, turn) {
            self.server.follow_turn(&session, turn);
            // The chat a subagent works for shows that it is at work.
            self.windows.redraw_chat(self.conversation.snapshot().chat_of(&session));
            // It went on just now, which decides where it stands among the others.
            self.server.chats_changed();
            if matches!(turn, TurnChange::Ended(_)) {
                self.archive_turns(&session);
                // It cost something, however it ended.
                self.read_account(AccountRead::Overview);
                self.usage_due(&session);
                self.server.requests_are_due(&session, self.approvals.view());
            }
            if is_news {
                self.turn_over(&session);
            }
        }
        // No press waits for these; the control log says what became of them.
        self.drain_session_effects(None).ok();
        outcome
    }

    /// Every window lists the chats of all folders by name, and shows it when `session` is not named `before` any
    /// more.
    fn show_new_name(&mut self, session: &SessionId, before: Option<&str>) {
        if self.conversation.snapshot().chat_name(session).as_deref() != before {
            self.kernel.redraw();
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
            Some(ExecutionStatus::Running { .. }) => self.server.follow_turn(&session, TurnChange::Started(generation)),
            Some(ExecutionStatus::Idle | ExecutionStatus::CutOff) => {
                self.server.follow_turn(&session, TurnChange::Ended(generation));
                self.archive_turns(&session);
            }
            _ => {}
        }
        self.windows.redraw_chat(self.conversation.snapshot().chat_of(&session));
        self.usage_due(&session);
        if report.has_ended {
            // As much news as the event would have been that nobody heard.
            self.read_account(AccountRead::Overview);
            self.turn_over(&session);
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
        self.look_for_lost();
        self.with_own::<ConversationScope, _>(|own, effects| own.tell_of_checkpoints(effects)).1.ok();
        let effects = self.conversation.session.take_effects();
        let sent = approval_desk::controls_of(effects).into_iter().map(|control| self.send_control(window, control));
        sent.fold(Ok(()), Result::and)
    }

    /// Hands `control` to the engine and keeps its outcome. An engine that starts on demand is asked
    /// off this thread; `window` is told at once when nobody can take it, and later when it failed.
    pub(super) fn send_control(&mut self, window: Option<WindowId>, control: EngineControl) -> Result<(), HostError> {
        // No engine makes transcripts: the cloud does, for the host.
        let made_here = match &control {
            EngineControl::StartTranscript { key, kind, url } if self.server.makes_transcripts() => {
                Some(self.start_transcript(key, *kind, url))
            }
            EngineControl::CancelTranscript { key, job } if self.server.makes_transcripts() => {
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
            if self.conversation.session.turn_asked(window, &control) {
                return self.follow_turns(window);
            }
            return self.hand_over(control_job(engine, window, control.clone(), None), control);
        }
        let result = match self.server.control() {
            Some(engine) => engine.control(&control),
            None => Err(ControlFailure::EngineOffline),
        };
        let revert_session = match &control {
            EngineControl::Revert { session, .. } => Some(session.clone()),
            _ => None,
        };
        self.conversation.keep_control(control, result);
        self.with_own::<ConversationScope, _>(|own, effects| own.tell_of_checkpoints(effects)).1.ok();
        self.kernel.redraw();
        if matches!(result, Err(ControlFailure::Busy | ControlFailure::Unconfirmed))
            && revert_session.as_ref().is_some_and(|session| self.conversation.snapshot().moving.contains_key(session))
        {
            return Ok(());
        }
        Ok(result?)
    }

    fn hand_over(&mut self, job: Job<ConversationScope>, control: EngineControl) -> Result<(), HostError> {
        // Nothing reached the engine.
        self.submit(job).map_err(|busy| {
            self.conversation.keep_control(control, Err(ControlFailure::EngineOffline));
            self.with_own::<ConversationScope, _>(|own, effects| own.tell_of_checkpoints(effects)).1.ok();
            self.kernel.redraw();
            busy.into()
        })
    }

    /// Has the engine asked for whatever begins a turn without a message of its own and is next in its chat. What the
    /// window `pressed_in` made and no lane takes is its answer; any other window is told.
    fn follow_turns(&mut self, pressed_in: Option<WindowId>) -> Result<(), HostError> {
        let Some(engine) = self.server.engine().cloned() else { return Ok(()) };
        let mut answer = Ok(());
        while let Some((window, control)) = self.conversation.session.next_turn() {
            let way = self.way_beside().ok();
            let job = control_job(Arc::clone(&engine), window, control.clone(), way);
            match (self.hand_over(job, control), window) {
                (Err(busy), Some(other)) if window != pressed_in => self.windows.tell(other, busy),
                (handed, _) => answer = answer.and(handed),
            }
        }
        answer
    }

    /// Whether the engine can be told to stop a turn now. The session domain asks once per turn, so it is only told
    /// when the question can leave. That finds a place even while the lane is full of others.
    fn stop_ready(&self) -> Result<(), HostError> {
        if !self.server.is_reachable() {
            return Err(ControlFailure::EngineOffline.into());
        }
        self.has_room_to_stop()
    }

    fn has_room_to_stop(&self) -> Result<(), HostError> {
        self.server.engine().map(|_| self.kernel.lanes.control.has_kept_room()).transpose()?;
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

    /// Attaches the picture `png` that was pasted into the composer of `window`.
    pub(super) fn attach_picture(&mut self, window: WindowId, png: &[u8]) -> Result<(), HostError> {
        let key = self.draft_key(window).ok_or(HostError::NoWorkspace)?;
        let locale = self.windows.get(&window).ok_or(HostError::UnknownWindow)?.summary.locale;
        let name = codepuppy_ui::I18nCatalog::new(locale).text(Message::ComposerCopyImage);
        let attachment = conversation_binding::pasted_picture(png, name);
        self.kernel.redraw();
        self.conversation.session.apply(codepuppy_session::Command::AttachToDraft {
            key,
            attachment,
            content: None,
        })?;
        Ok(())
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
        let name = name_of(&path);
        let media = is_clip(&name, &attachment.mime);
        let url = attachment.url.clone();
        let draft = self.conversation.snapshot().drafts.get(&key);
        let added = !draft.is_some_and(|draft| draft.attachments.iter().any(|held| held.url == url));
        let reading = ReadingFile { window, key: key.clone(), url, name, typed, added };
        self.kernel.redraw();
        self.conversation.session.apply(codepuppy_session::Command::AttachUnread { key, attachment })?;

        let (asked, unread, check) = (reading.clone(), reading.clone(), FileCheck::of(self.approvals.protected()));
        let read = move || -> Settle<ConversationScope> {
            // As it was before it was read: one that is written meanwhile is another one at the press.
            let told = codepuppy_engine::version_now(&asked.url, None).and_then(|now| now.told);
            let read = read_attachment(&check, &path, media);
            let read = read.map(|read| read.map(|read| FileVersion { told, read: Some(read), before: None }));
            Box::new(move |own, _, effects| {
                own.attachment_read(&asked, read, effects);
                None
            })
        };
        // It is on the draft already, which stays whoever is signed in.
        let read = Job::on(LaneName::Folder, read).asked_in(window).within(&[]);
        let read = read.if_lost(move |own, _, effects| {
            own.attachment_refused(&unread, effects);
        });
        self.submit(read).map_err(|busy| {
            self.with_own::<ConversationScope, _>(|own, effects| own.attachment_refused(&reading, effects)).1.ok();
            busy.into()
        })
    }

    /// Reads the clips an edited message of `session` brought along, as if they had just been attached: the message goes
    /// out with what is said in them again.
    fn read_clips_again(&mut self, session: &SessionId) {
        let snapshot = self.conversation.snapshot();
        let drafts = snapshot.drafts.iter().filter(|(key, _)| key.session.as_ref() == Some(session));
        let files = drafts.flat_map(|(key, draft)| draft.attachments.iter().map(move |file| (key, file)));
        let clips: Vec<(DraftKey, PathBuf)> = files
            .filter(|(key, file)| {
                let is_known = snapshot.media.held_by(key, &file.url).is_some();
                !is_known && !snapshot.media.is_reading(key, &file.url)
            })
            .filter_map(|(key, file)| Some((key.clone(), clip_at(file)?)))
            .collect();
        for (key, path) in clips {
            // One the lane has no room for goes along without it, as one nobody makes a transcript of.
            self.attach_file(key.window, key, path, String::new()).ok();
        }
    }

    /// Looks at the file at `path` that was just named in `window`. One that does not go along is told at once;
    /// its message is held back all the same as long as it names the file.
    fn look_at_named_file(&mut self, window: WindowId, path: PathBuf) {
        let check = FileCheck::of(self.approvals.protected());
        let look = move || -> Settle<ConversationScope> {
            let refused = check.look_at(&path, true).err();
            Box::new(move |_, _, effects| {
                if let Some(why) = refused {
                    let error = HostError::FileRefused(RefusedFile { name: name_of(&path), why });
                    effects.raise(HostEffect::Tell { window, error });
                }
                None
            })
        };
        // A lane without room for it changes nothing: the file is looked at as the message goes out.
        self.submit(Job::on(LaneName::Folder, look).asked_in(window).within(&[Scope::Account]).lost_untold()).ok();
    }

    /// Takes the attachment at `url` off `window`'s draft. A transcript nothing else needs ends.
    fn remove_attachment(&mut self, window: WindowId, url: String) -> Result<(), HostError> {
        let key = self.draft_key(window).ok_or(HostError::NoWorkspace)?;
        self.kernel.redraw();
        self.conversation.session.apply(codepuppy_session::Command::RemoveDraftAttachment { key, url })?;
        // The file is off the draft either way; a cancel that found no engine has nothing to end.
        self.drain_session_effects(None).ok();
        Ok(())
    }

    /// Says of the messages that came back into their drafts by what became of the engine that they were not sent, and
    /// of the chats that were to be summed up that they are not.
    fn tell_of_returned(&mut self) {
        for key in self.conversation.session.take_returned_queued() {
            self.kernel.redraw();
            self.own::<ConversationScope>().say_unsent(key, Some(Unsent::Stopped(SendNotice::EngineOffline)));
        }
        for chat in self.conversation.session.take_dropped_summaries() {
            self.kernel.redraw();
            let shows = |window| self.draft_key(window).filter(|key| key.session.as_ref() == Some(&chat));
            let shown = self.windows.ids().into_iter().filter_map(shows).collect();
            self.own::<ConversationScope>().say_not_summed_up(chat, shown);
        }
    }

    /// Another account is signed in, or none: what was read of the chats for the one before is shown no more, and
    /// the way back and forward does not lead to where that one was. Each window stays in its chat, which is
    /// read again.
    pub(super) fn read_for_the_next_account(&mut self) {
        // Forgetting cannot fail.
        self.conversation.session.apply(codepuppy_session::Command::AccountChanged(self.account.here())).ok();
        self.tell_of_returned();
        self.with_own::<ConversationScope, _>(|own, effects| own.tell_of_checkpoints(effects)).1.ok();
        // Nor does one show that what it waited for could not be read.
        for (window, told) in self.server.nothing_is_awaited() {
            self.windows.take_back(window, told);
        }
        self.own::<ShellScope>().trails_begin_here();
        for window in self.windows.ids() {
            let Some(session) = self.chat_session(window) else { continue };
            if let Err(error) = self.read_history(window, &session) {
                self.windows.tell(window, error);
            }
        }
    }

    /// `window` goes to the chat `session`, and is told when its history cannot be read.
    pub(super) fn open_history(&mut self, window: WindowId, session: &SessionId) -> Result<(), HostError> {
        if let Some(chat) = self.windows.get(&window).and_then(|state| state.chat.as_ref()) {
            let opened =
                codepuppy_session::Command::ChatOpened { session: session.clone(), directory: chat.directory.clone() };
            // Opening a chat cannot fail.
            self.conversation.session.apply(opened).ok();
        }
        self.read_history(window, session)
    }

    /// Asks for the history of `session` when this host does not have all of it yet, could not read it before, or
    /// heard that the chat is gone. The engine holds it: one that does not run is started for it, off the frame.
    /// It has none of a chat that is [yet to begin](ConversationScope::is_yet_to_begin), and that is not gone.
    fn read_history(&mut self, window: WindowId, session: &SessionId) -> Result<(), HostError> {
        let snapshot = self.conversation.session.snapshot();
        let shown = snapshot.has_all_of(session) && !snapshot.is_gone(session) && !self.server.is_awaited(session);
        if shown {
            self.usage_due(session);
        }
        if shown || self.server.engine().is_none() || self.conversation.is_yet_to_begin(session) {
            return Ok(());
        }
        if self.server.is_reachable() {
            self.read_for(window, session.clone());
            return Ok(());
        }
        let owner = LeaseOwner::Session { id: session.clone() };
        self.start_engine_for(window, owner, "conversation.open", Wanted::History(session.clone()))
    }

    /// The pending approval card `state` should display (via [`ApprovalsView::shown_in`] ->
    /// [`ApprovalsView::of_chat`]), shared by the conversation dock and the cross-page overlay.
    pub(super) fn pending_approval_card(
        &self,
        state: &WindowState,
    ) -> Option<(feature_conversation::InlineApprovalView, feature_conversation::ApprovalSubjectView)> {
        let catalog = codepuppy_ui::I18nCatalog::new(state.summary.locale);
        let asked = self.shown_approval(state)?;
        let chat = state.chat.as_ref().and_then(|chat| chat.session.as_ref());
        Some(conversation_binding::approval_view(self.conversation.snapshot(), chat, asked, &catalog))
    }

    pub(super) fn conversation_props(&self, window: WindowId, state: &WindowState) -> feature_conversation::ViewProps {
        self.conversation_props_with(window, state, self.models.snapshot())
    }

    pub(super) fn conversation_props_with(
        &self,
        window: WindowId,
        state: &WindowState,
        models: &ModelsSnapshot,
    ) -> feature_conversation::ViewProps {
        let (key, part) = (self.draft_key(window), state.parts.conversation());
        let catalog = codepuppy_ui::I18nCatalog::new(state.summary.locale);
        let session = state.chat.as_ref().and_then(|chat| chat.session.as_ref());
        let snapshot = self.conversation.snapshot();
        let preedit = part.preedit(key.as_ref()).map(str::to_owned);
        let mut props = conversation_binding::props(snapshot, key.as_ref(), preedit);
        conversation_binding::show_helpers(&mut props, snapshot, &catalog);
        if let Some((card, subject)) = self.pending_approval_card(state) {
            props.approval = Some(card);
            props.approval_subject = Some(subject);
        } else {
            // What the engine waits for comes first.
            props.approval = self.upload_card(window).map(|(_, card)| card);
        }
        match self.waiting_send(window) {
            Some(SendWaits::Before) => props.submission = feature_conversation::SubmissionState::Follows,
            Some(SendWaits::Extensions) => {
                props.submission = feature_conversation::SubmissionState::FollowsExtensions;
            }
            Some(SendWaits::Engine) => props.submission = feature_conversation::SubmissionState::Held,
            Some(SendWaits::User) => props.submission = feature_conversation::SubmissionState::Rests,
            Some(SendWaits::Account) => props.submission = feature_conversation::SubmissionState::AwaitsAccount,
            Some(SendWaits::Disk) => props.submission = feature_conversation::SubmissionState::AwaitsDisk,
            None => {}
        }
        let bound = key.as_ref().and_then(|key| snapshot.bound_model(key));
        if bound.is_some_and(|(model, _)| self.models.is_of_the_platform(model)) && self.account.waits_for_credentials()
        {
            props.held_up_by = Some(Message::AccountUnreachable);
        }
        // Also of a chat nothing was read of yet.
        if session.is_some_and(|session| self.server.is_out_of_reach(session)) {
            props.execution = feature_conversation::ExecutionView::Disconnected { pending_reconcile: false };
        }
        props.choosing_tier = part.choosing_tier;
        props.os_sandbox = codepuppy_platform::host_target() == codepuppy_platform::HostTarget::MacOs;
        if let Some(checkpoint) = props.checkpoint.as_mut() {
            let discards = checkpoint.discards.filter(|discards| *discards > 0);
            checkpoint.detail = discards.map(|discards| catalog.discarded_messages(discards));
        }
        props.attachment_input.clone_from(&part.attachment_input);
        props.comments = self.comment_chips(key.as_ref());
        self.conversation.show_record(state, &mut props);
        props.offers = self.open_offers(window).map(|open| {
            let tier = props.tier.unwrap_or_default();
            let query = Asked::of(&props.draft).map(|asked| asked.query()).unwrap_or_default();
            conversation_binding::offers_view(&open.groups, open.marked, query, tier, &catalog)
        });
        props.chats = self.conversation.past_chats(state);
        props.chats_loading = self.server.is_listing_chats();
        props.chat_query = part.chat_search.clone().unwrap_or_default();
        // Where this window scrolled in this session: it outlives a switch to another page.
        if let Some(session) = session {
            let viewport = ViewportKey { window, session: session.clone() };
            let approvals = self.approvals.view();
            let asked = &approvals.calls_in(session);
            let child_waits = |child: &SessionId| {
                snapshot.is_in_chat(child, session) && approvals.waits_for(child, snapshot).is_some()
            };
            // Read once a page, and only for one with a picture.
            let runs = std::cell::OnceCell::new();
            let folder = state.chat.as_ref().map(|chat| &chat.directory);
            let picture = |made: &codepuppy_session::MadePicture| {
                self.conversation.picture_standing(made, folder, runs.get_or_init(|| self.runs_of_mine()))
            };
            let project = self.chat_project(window).map(|(project, ..)| project);
            let (view, ledger) = (self.extensions.view(), self.extensions.ledger());
            let known = chat_installs::Known { view, ledger, project: project.as_ref() };
            let calls = conversation_binding::Calls {
                opened: &part.opened_cards,
                asked,
                models,
                child_waits: &child_waits,
                installs: &|call| chat_installs::card(call, &known, &catalog),
                picture: &picture,
                sign_in: &|failed| connector_sign_in::of_step(failed, folder?, view),
            };
            conversation_binding::show_rows(&mut props, snapshot, &viewport, calls);
        }
        props
    }

    /// Whether the chat on the page of `window` has an answer on its way, a command that runs or a message that
    /// waits to be sent.
    pub(super) fn has_to_stop(&self, window: WindowId) -> bool {
        let is_shown = |state: &WindowState| state.summary.surface == Surface::Conversation;
        let key = self.draft_key(window);
        let session = key.as_ref().and_then(|key| key.session.as_ref());
        let runs = session.is_some_and(|session| self.conversation.snapshot().can_be_stopped(session));
        self.windows.get(&window).is_some_and(is_shown)
            && (self.waiting_send(window).is_some()
                || runs
                || key.is_some_and(|key| self.conversation.call_of(&key).is_some_and(|call| !call.is_stopped)))
    }

    /// What the first message of the chat `window` shows that waits to be sent waits for. `None` when none waits.
    pub(super) fn waiting_send(&self, window: WindowId) -> Option<SendWaits> {
        self.conversation.snapshot().waits_in(&self.draft_key(window)?, self.kernel.lanes.free_command().is_some())
    }

    /// Adds `typed` to the field keyed `key` of the question `id`, whichever chat a window shows.
    pub(super) fn type_answer(&mut self, id: ElicitationRequestId, key: &str, typed: &str) {
        let asked = self.conversation.snapshot().elicitations.get(&id);
        let text = asked.zip(feature_conversation::elicitation_field(key)).and_then(|(asked, field)| {
            let (_, asked_for) = asked.active().into_iter().find(|(index, _)| *index == field)?;
            Some((field, format!("{}{}", asked.typed(&asked_for.key), input::single_line(typed))))
        });
        // One that is over meanwhile takes nothing.
        let Some((field, text)) = text else { return };
        let edit = ElicitationEdit::Type(text);
        self.conversation.session.apply(codepuppy_session::Command::EditElicitation { id, field, edit }).ok();
        self.kernel.redraw();
    }

    /// Fills in the field at index `field` of the question `window` shows.
    pub(super) fn fill_elicitation(&mut self, window: WindowId, field: usize, edit: ElicitationEdit) {
        let state = self.windows.get(&window);
        let Some(id) = state.and_then(|state| self.conversation.pressed_elicitation(state)) else { return };
        // An edit of a question that is over changes nothing.
        self.conversation.session.apply(codepuppy_session::Command::EditElicitation { id, field, edit }).ok();
        self.kernel.redraw();
    }

    /// Tells the engine what the user made of the question `window` shows, once and off this thread. The
    /// card stays until it took that.
    fn settle_elicitation(&mut self, window: WindowId, verdict: ElicitationVerdict) -> Result<(), HostError> {
        let state = self.windows.get(&window);
        let Some(id) = state.and_then(|state| self.conversation.pressed_elicitation(state)) else { return Ok(()) };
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

/// Plain user-facing error for a go-back wish that failed or was dropped while waiting.
const fn checkpoint_notice_error(reason: CheckpointDropReason) -> HostError {
    match reason {
        CheckpointDropReason::Busy => HostError::Control(ControlFailure::Busy),
        CheckpointDropReason::EngineOffline => HostError::Control(ControlFailure::EngineOffline),
        CheckpointDropReason::Refused
        | CheckpointDropReason::EngineChanged
        | CheckpointDropReason::AccountChanged
        | CheckpointDropReason::ChatChanged => HostError::OperationRefused(Message::ConversationEditFailed),
    }
}

/// `control` for the engine. What a transcript needs may start the engine first, as a prompt may, and is
/// withdrawn after it. A stop gets through while the lane is full of other requests, and there is one of it
/// for each turn that runs.
fn control_job(
    engine: Arc<LazyEngine>,
    window: Option<WindowId>,
    control: EngineControl,
    way: Option<WayOut>,
) -> Job<ConversationScope> {
    let (lane, stops) = match control {
        EngineControl::StartTranscript { .. } | EngineControl::CancelTranscript { .. } => (LaneName::Prompt, false),
        // The next prompt of the chat goes out behind it.
        EngineControl::Revert { .. }
        | EngineControl::Unrevert { .. }
        | EngineControl::Compact { .. }
        | EngineControl::SendNow(_) => (LaneName::Prompt, false),
        EngineControl::Interrupt { .. } | EngineControl::StopCommand { .. } => (LaneName::Control, true),
        EngineControl::CancelQueued { .. } => (LaneName::Control, false),
        // They may start the engine first, which no stop waits for.
        EngineControl::Rename { .. } | EngineControl::Delete { .. } => (LaneName::Engine, false),
    };
    let (lane, turn) = way.unwrap_or((lane, None));
    let unheard = control.clone();
    let ask = move || -> Settle<ConversationScope> {
        turn.into_iter().for_each(|turn| _ = turn.recv());
        let result = engine.control(&control);
        Box::new(move |own, standing, effects| {
            let result = if standing.is_of_another_account() { Err(ControlFailure::Unconfirmed) } else { result };
            own.control_ended(control, result, effects)
        })
    };
    let ask = Job::on(lane, ask).asked_in(window).if_lost(move |own, _, effects| {
        own.control_ended(unheard, Err(ControlFailure::Unconfirmed), effects);
    });
    if stops { ask.in_a_kept_place() } else { ask }
}

impl DesktopHost {
    /// `window` is polled: the events before that were handed over together.
    pub(crate) fn settle_composition(&self, window: WindowId) {
        self.core.borrow_mut().own::<ConversationScope>().settle_composition(window);
    }

    /// The input method writes `text`: into the draft it was composed in, or into the one of now when nothing was.
    pub(super) fn write_composed(&self, window: WindowId, text: &str) {
        let mut core = self.core.borrow_mut();
        core.kernel.mark(StartupMilestone::InputReady);
        let composed = core.own::<ConversationScope>().window(window).and_then(|part| part.composing.take());
        let composed_of = composed.and_then(|composed| composed.of);
        if let Some(key) = composed_of.clone().or_else(|| core.draft_key(window)) {
            // A refused edit leaves the draft as it was.
            core.conversation.append_draft(&key, text).ok();
        }
        if let Some(key) = composed_of {
            core.conversation.session.set_composing(&key, false);
        }
    }

    /// A press on the conversation page.
    pub fn conversation_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let (scroll, action) = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            // A number means what was drawn with it; what is offered now decides about everything else.
            let drawn = state.pressed(|drawn| drawn.page.as_ref()?.conversation());
            let props = match drawn.filter(|_| matches!(intent, UiIntent::Choose { .. })) {
                Some(drawn) => Cow::Borrowed(drawn),
                None => {
                    let models = core.window_models(window, &core.settings.shared_snapshot());
                    Cow::Owned(core.chat_page(window, state, &models))
                }
            };
            let scroll = feature_conversation::scroll_intent(&props, intent);
            (scroll, feature_conversation::intent_action(&props, intent))
        };
        if let Some(scroll) = scroll {
            return self.scroll_conversation(window, scroll);
        }
        match action {
            Some(action) if self.accepts(window, action.depends_on()) => self.conversation_action(window, action),
            _ => Ok(()),
        }
    }

    /// Moves `window`'s view of its chat's history. The position is kept for this window and
    /// session, so it outlives a switch to another page; [`TimelineScroll::Latest`] follows new
    /// messages again.
    pub fn scroll_conversation(&self, window: WindowId, scroll: TimelineScroll) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
        let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let page = core.conversation_props(window, state);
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
                core.conversation.write_draft(key, text)?;
                core.composer_typed(window);
                return Ok(());
            }
            ConversationAction::Send => ModelsAction::Send,
            ConversationAction::SendWith(delivery) => ModelsAction::SendWith(delivery),
            ConversationAction::GoOn => {
                let mut core = self.core.borrow_mut();
                let key = core.draft_key(window).ok_or(HostError::NoChatSession)?;
                let directory = core.chat_folder(window).cloned().ok_or(HostError::NoChatSession)?;
                core.kernel.redraw();
                return core.continue_turn(key, directory);
            }
            ConversationAction::ReconcileNow => ModelsAction::Reconcile,
            ConversationAction::Stop => {
                let mut core = self.core.borrow_mut();
                let key = core.draft_key(window);
                let taken = key.as_ref().map(|key| core.conversation.session.stop_waiting_in(key)).unwrap_or_default();
                let is_taken_back = core.were_taken_back(&taken);
                let running = |session: &SessionId| core.conversation.snapshot().can_be_stopped(session);
                let session = core.chat_session(window);
                let is_running = session.as_ref().is_some_and(running);
                if key.is_some_and(|key| core.conversation.call_of(&key).is_some()) {
                    core.stop_ready()?;
                    core.kernel.mark(StartupMilestone::InputReady);
                    core.stop_call(window)?;
                    if !is_running {
                        return Ok(());
                    }
                }
                if is_taken_back && !is_running {
                    return Ok(());
                }
                let session = session.ok_or(HostError::NoChatSession)?;
                // Whether or not an engine still answers.
                core.stop_computer_use();
                core.stop_ready()?;
                core.kernel.mark(StartupMilestone::InputReady);
                core.kernel.redraw();
                core.conversation.session.apply(codepuppy_session::Command::RequestStop { session })?;
                return core.drain_session_effects(Some(window));
            }
            ConversationAction::SteerQueued(item) => {
                let mut core = self.core.borrow_mut();
                let key = core.draft_key(window).ok_or(HostError::NoChatSession)?;
                let directory = core.chat_folder(window).cloned().ok_or(HostError::NoChatSession)?;
                core.kernel.redraw();
                if core.conversation.snapshot().is_set_aside(&key, &item) {
                    return core.submit_prompt(Some(&item), key, directory, PromptDelivery::Steer);
                }
                core.conversation.session.apply(codepuppy_session::Command::SendNow { key, directory, item })?;
                core.follow_waiting_sends();
                return core.drain_session_effects(Some(window));
            }
            ConversationAction::TakeBackQueued(item) => {
                let mut core = self.core.borrow_mut();
                let key = core.draft_key(window).ok_or(HostError::NoChatSession)?;
                let directory = core.chat_folder(window).cloned().ok_or(HostError::NoChatSession)?;
                core.kernel.redraw();
                core.conversation.session.take_back_waiting(&key, &item, directory);
                core.follow_waiting_sends();
                core.windows.ask_system(window, SystemAsk::Focus(feature_conversation::COMPOSER));
                return Ok(());
            }
            ConversationAction::CancelQueued(item) => {
                // The engine owns the queue; its inbox event takes the item off the timeline.
                let mut core = self.core.borrow_mut();
                core.kernel.redraw();
                let key = core.draft_key(window).ok_or(HostError::NoChatSession)?;
                let asked = core.conversation.session.delete_waiting(&key, &item)?;
                core.follow_waiting_sends();
                return asked.map_or(Ok(()), |asked| core.send_control(Some(window), asked));
            }
            ConversationAction::Page(action) => return self.chat_page_action(window, action),
            ConversationAction::EditMessage(message) => return self.edit_message(window, &message),
            ConversationAction::UndoEdit => return self.undo_edit(window),
            ConversationAction::OpenPreview(resource) => return self.open_preview(window, resource),
            ConversationAction::Picture { part, press } => return self.picture_action(window, &part, press),
            ConversationAction::CancelTask(id) => {
                self.core.borrow().workspace.end_connector_task(&id);
                return Ok(());
            }
            ConversationAction::OpenBlock { info, source } => {
                let mut core = self.core.borrow_mut();
                return core.open_answer_block(window, info, &source);
            }
            ConversationAction::SaveTable { text, number } => {
                return self.core.borrow_mut().save_answer_table(window, &text, number);
            }
            ConversationAction::SavePicture(address) => {
                return self.core.borrow_mut().save_answer_picture(window, address);
            }
            ConversationAction::PlayFrom(seconds) => return self.core.borrow_mut().play_from(window, seconds),
            ConversationAction::OpenLink(link) => return self.core.borrow_mut().follow_link(window, &link),
            // A press queues the decision; its policy rule, journal and reply are written off the
            // frame and the card leaves at once.
            ConversationAction::AnswerApproval(answer) => return self.submit_approval(window, answer),
            ConversationAction::Attach => return self.core.borrow_mut().attach_typed_file(window),
            ConversationAction::PickOffer(index) => return self.press_offer(window, index),
            ConversationAction::ChooseFiles => {
                let mut core = self.core.borrow_mut();
                let target = core.drop_target(window);
                let mut own = core.own::<ConversationScope>();
                own.window(window).ok_or(HostError::UnknownWindow)?.chooses_files = Some(target);
                core.windows.redraw(window);
                return Ok(());
            }
            ConversationAction::ToggleContext => {
                self.core.borrow_mut().turn_context(window);
                return Ok(());
            }
            ConversationAction::Compact => return self.core.borrow_mut().compact_chat(window),
            ConversationAction::ToggleInfo => return self.core.borrow_mut().turn_info(window),
            ConversationAction::ExportMarkdown => {
                return self.core.borrow_mut().export_chat(window, RecordFormat::Markdown);
            }
            ConversationAction::ExportJson => return self.core.borrow_mut().export_chat(window, RecordFormat::Json),
            ConversationAction::RemoveAttachment(url) => {
                return self.core.borrow_mut().remove_attachment(window, url);
            }
            ConversationAction::OpenPicture(id) => return self.core.borrow_mut().open_picture(window, id),
            ConversationAction::ClosePicture => {
                return self.core.borrow_mut().own::<ConversationScope>().look_at(window, None);
            }
            ConversationAction::AskToRead { message, part } => {
                return self.core.borrow_mut().ask_to_read(window, &message, &part);
            }
            ConversationAction::ShowComment(id) => return self.show_comment(window, id),
            ConversationAction::RemoveComment(id) => {
                self.core.borrow_mut().own::<ConversationScope>().remove_comment(window, id);
                return Ok(());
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
            ConversationAction::OpenElicitationPage { field } => {
                let mut core = self.core.borrow_mut();
                let state = core.windows.get(&window);
                if let Some(page) = state.and_then(|state| core.conversation.pressed_page(state, field)) {
                    core.own::<ConversationScope>().show_page(window, page);
                }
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
                if !part.opened_cards.remove(&card) {
                    part.opened_cards.insert(card);
                }
                core.windows.redraw(window);
                return Ok(());
            }
        };
        self.models_action(window, models_action)
    }

    /// Takes the chat of `window` back to before its message `message`, whose text the composer has then.
    fn edit_message(&self, window: WindowId, message: &MessageId) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let key = core.draft_key(window).ok_or(HostError::NoChatSession)?;
        let stops = key.session.as_ref().is_some_and(|chat| core.conversation.snapshot().can_be_stopped(chat));
        let folder = core.chat_folder(window).cloned().ok_or(HostError::NoWorkspace)?;
        let address = |path: &str| conversation_binding::address_in(&folder, path);
        // What a command would still say has no place after a message that is taken back. As long as its stop finds no
        // place the chat stays as it is.
        if core.conversation.call_of(&key).is_some_and(|call| !call.is_stopped) {
            core.has_room_to_stop()?;
        }
        let Some(control) = core.conversation.session.edit_message(&key, message, address) else { return Ok(()) };
        core.with_own::<ConversationScope, _>(|own, effects| own.tell_of_checkpoints(effects)).1.ok();
        let stopped = core.stop_call(window);
        if stops {
            core.stop_computer_use();
        }
        core.kernel.redraw();
        let edited = core.send_control(Some(window), control);
        stopped.and(edited)
    }

    /// Leaves the chat of `window` as it was before one of its messages was edited.
    fn undo_edit(&self, window: WindowId) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let key = core.draft_key(window).ok_or(HostError::NoChatSession)?;
        let Some(control) = core.conversation.session.undo_edit(&key) else { return Ok(()) };
        core.with_own::<ConversationScope, _>(|own, effects| own.tell_of_checkpoints(effects)).1.ok();
        core.kernel.redraw();
        core.send_control(Some(window), control)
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
        core.with_own::<ConversationScope, _>(|own, effects| own.tell_of_checkpoints(effects)).1.ok();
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
        core.conversation.session.wake_outgoing_backoff();
        core.with_own::<ConversationScope, _>(|own, effects| own.tell_of_checkpoints(effects)).1.ok();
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod read_attachment_tests {
    use std::sync::Mutex;

    use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, SessionId, WindowId, WorkspaceId};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::permissions::PermissionTier;
    use codepuppy_contracts::ports::SequentialIdMint;
    use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest};
    use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot, SendFailure};
    use codepuppy_platform::own_files;
    use codepuppy_session::{
        AttachmentRef, Command as SessionCommand, DraftKey, PromptOrigin, PromptReconcilePort, PromptTransportPort,
        ReconcileOutcome, SessionService, SubmitOutcome,
    };

    use super::*;

    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("cp-read-attachment-{name}"));
            let _ = own_files::remove_folder(&root);
            own_files::make_folder(&root).unwrap();
            Self(own_files::real(&root).unwrap())
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            let _ = own_files::remove_folder(&self.0);
        }
    }

    struct LoseFirstEngine {
        lose_next: std::sync::atomic::AtomicBool,
        sent: Mutex<Vec<PromptSubmissionSnapshot>>,
    }

    impl PromptTransportPort for LoseFirstEngine {
        fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
            self.sent.lock().unwrap().push(submission.clone());
            if self.lose_next.swap(false, std::sync::atomic::Ordering::SeqCst) {
                PromptAdmission::Rejected {
                    failure: SendFailure::Ambiguous {
                        correlation_id: submission.message_id.as_str().to_owned(),
                        cause: AmbiguousCause::Timeout,
                    },
                }
            } else {
                PromptAdmission::Admitted
            }
        }
    }

    impl PromptReconcilePort for LoseFirstEngine {
        fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
            ReconcileOutcome::StillUnknown
        }
    }

    fn file_check(root: &Path) -> FileCheck {
        let layout =
            DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.join("data-root")).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, None).unwrap();
        FileCheck::of(host.core.borrow().approvals.protected())
    }

    #[test]
    fn non_media_table_text_and_image_revisions_come_from_read_attachment_and_change_message_id() {
        let folder = TestFolder::new("ordinary");
        let check = file_check(&folder.0);
        let dir = CanonicalDirectory::new(folder.0.to_str().unwrap()).unwrap();
        let ids = SequentialIdMint::default();

        // A table (.csv), a text file (.txt), and an image (.png) attached by path.
        let samples: [(&str, &[u8], &[u8]); 3] = [
            ("notes.csv", b"a,b\n1,2\n", b"a,b\n1,3\n"),
            ("notes.txt", b"first version\n", b"second version\n"),
            ("shot.png", b"\x89PNG\r\n\x1a\nv1", b"\x89PNG\r\n\x1a\nv2"),
        ];

        for (index, (name, v1, v2)) in samples.into_iter().enumerate() {
            own_files::put(&folder.0, name, v1).unwrap();
            let path = folder.0.join(name);
            let rev1 = read_attachment(&check, &path, false).unwrap();
            assert_eq!(rev1, Some(Sha256Digest::hash_bytes(v1)), "{name}: must carry content digest");

            let mut sessions = SessionService::new();
            let key = DraftKey {
                window: WindowId::new((index + 1) as u64),
                workspace: WorkspaceId::new("ws_1").unwrap(),
                session: Some(SessionId::new(format!("ses_{index}")).unwrap()),
            };
            let attachment = AttachmentRef {
                mime: String::new(),
                url: format!("file://{}", path.display()),
                filename: Some(name.to_owned()),
            };
            let engine =
                LoseFirstEngine { lose_next: std::sync::atomic::AtomicBool::new(true), sent: Mutex::new(Vec::new()) };

            sessions.apply(SessionCommand::SelectTier { key: key.clone(), tier: PermissionTier::Auto }).unwrap();
            sessions.apply(SessionCommand::EditDraft { key: key.clone(), text: String::from("甲") }).unwrap();
            sessions
                .apply(SessionCommand::AttachToDraft {
                    key: key.clone(),
                    attachment: attachment.clone(),
                    content: rev1,
                })
                .unwrap();
            let SubmitOutcome::Unconfirmed { message_id: first_id, .. } =
                sessions.submit_prompt(&key, dir.clone(), PromptOrigin::Composer, &engine, &ids).unwrap()
            else {
                panic!("{name}: expected unconfirmed");
            };

            // Edit the file on disk, remove and re-attach using `read_attachment`.
            own_files::put(&folder.0, name, v2).unwrap();
            let rev2 = read_attachment(&check, &path, false).unwrap();
            assert_eq!(rev2, Some(Sha256Digest::hash_bytes(v2)), "{name}: updated content digest");
            assert_ne!(rev2, rev1, "{name}: digest must change when file changes");

            sessions
                .apply(SessionCommand::RemoveDraftAttachment { key: key.clone(), url: attachment.url.clone() })
                .unwrap();
            sessions.apply(SessionCommand::AttachToDraft { key: key.clone(), attachment, content: rev2 }).unwrap();
            let SubmitOutcome::Admitted { message_id: second_id, .. } =
                sessions.submit_prompt(&key, dir.clone(), PromptOrigin::Composer, &engine, &ids).unwrap()
            else {
                panic!("{name}: expected admitted");
            };
            assert_ne!(second_id, first_id, "{name}: edited file must mint a new message id");
        }

        // Media clip within the read-whole limit also carries its content digest; folders carry none.
        own_files::put(&folder.0, "clip.mp4", b"video-bytes").unwrap();
        assert_eq!(
            read_attachment(&check, &folder.0.join("clip.mp4"), true).unwrap(),
            Some(Sha256Digest::hash_bytes(b"video-bytes"))
        );
        let sub = folder.0.join("subdir");
        own_files::make_folder(&sub).unwrap();
        assert_eq!(read_attachment(&check, &sub, false).unwrap(), None);
    }
}
