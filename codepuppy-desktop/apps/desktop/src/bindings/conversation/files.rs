//! The files that go with messages, as the page of a chat shows them: over the text of the composer, in a message on its
//! way and in the ones that arrived. What each looks like and where its reader stands is known beside the chat.

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, PartId};
use codepuppy_contracts::session::{GivenFrom, StepResult};
use codepuppy_engine::{file_part, reader_of};
use codepuppy_models::ImageRoute;
use codepuppy_preview::{LargePicture, ShownFiles};
use codepuppy_session::timeline::{AttachmentPart, FileState, ReadingFault, SessionTimeline, given_part};
use codepuppy_session::{
    AttachmentClass, AttachmentRef, Draft, ReaderStates, ToolDisplaySnapshotV1, classify_attachment,
};
use codepuppy_ui::components::{Picture, PictureRoute};
use codepuppy_ui::{Message, Tone};
use feature_conversation::{
    AttachmentChipView, ChipStatus, FileNote, GivenFileView, GivenPlace, LargePictureView, PictureView,
    TimelineItemView, ViewProps,
};

/// What is known of the files the pages show.
#[derive(Clone, Copy)]
pub struct KnownFiles<'a> {
    pub looks: &'a ShownFiles,
    /// Where the connectors stand that read them, in the folder of the chat. `None` while the engine has not said it.
    pub readers: Option<&'a ReaderStates>,
}

/// The file at `url` with what its `name` and its `mime` say of it. `is_read_here` says that a tool of this computer
/// reads it.
fn file(url: &str, name: Option<&str>, mime: &str, is_read_here: impl FnOnce(&str) -> bool) -> AttachmentChipView {
    let name = name.unwrap_or(url);
    let class = classify_attachment(name, mime);
    let way = || {
        if is_read_here(name) { Message::ConversationAttachmentLocal } else { Message::ConversationAttachmentInline }
    };
    AttachmentChipView {
        url: url.to_owned(),
        name: name.to_owned(),
        // The line under the text tells how the pictures get to the model.
        way: (class != AttachmentClass::Image).then(way),
        picture: class.is_seen().then_some(PictureView::Loading),
        ..AttachmentChipView::default()
    }
}

fn attached(file: &AttachmentRef) -> AttachmentChipView {
    self::file(&file.url, file.filename.as_deref(), &file.mime, |name| reader_of(name).is_some())
}

/// The files of `draft`, each with what `status` says about the one at an address.
pub(super) fn of_draft(draft: &Draft, status: impl Fn(&str) -> ChipStatus) -> Vec<AttachmentChipView> {
    let file = |file: &AttachmentRef| AttachmentChipView { status: status(&file.url), ..attached(file) };
    draft.attachments.iter().map(file).collect()
}

/// The files `said` takes along as `message`, by what they are once it arrived.
pub(super) fn on_their_way(said: &Draft, message: &MessageId) -> Vec<AttachmentChipView> {
    let files = said.attachments.iter().enumerate();
    files.map(|(index, file)| AttachmentChipView { part: file_part(message, index), ..attached(file) }).collect()
}

/// `sent`, as the engine has it, at the address it was attached by.
fn stored(sent: &AttachmentPart) -> AttachmentChipView {
    let file = file(&sent.url, sent.filename.as_deref(), &sent.mime, |_| sent.reader.is_some());
    AttachmentChipView { size: sent.size, ..file }
}

/// The files the engine has of `message`, which waits in its queue, by what they are once it arrived. Until then they
/// are read where they were attached.
pub(super) fn in_queue(files: &[AttachmentPart], message: &MessageId) -> Vec<AttachmentChipView> {
    let files = files.iter().enumerate();
    files.map(|(index, sent)| AttachmentChipView { part: file_part(message, index), ..stored(sent) }).collect()
}

/// `sent`, which is the part `part` of a message.
pub(super) fn arrived(sent: &AttachmentPart, part: &PartId) -> AttachmentChipView {
    AttachmentChipView { url: String::new(), part: Some(part.clone()), ..stored(sent) }
}

/// The files the call `call` gave, as `tool` has them.
pub(super) fn given(call: &PartId, tool: &ToolDisplaySnapshotV1) -> Vec<GivenFileView> {
    let Some(StepResult::Given(files)) = tool.facts.result.as_deref() else { return Vec::new() };
    let view = |file: &codepuppy_contracts::session::GivenFile| {
        let (mime, place) = match &file.from {
            GivenFrom::Call { mime } => (Some(mime.clone()), GivenPlace::Call),
            GivenFrom::Task { run, id } => (None, GivenPlace::Task { run: run.clone(), id: id.clone(), path: None }),
        };
        // What is not here yet cannot be seen.
        let is_picture = mime.as_deref().is_some_and(|mime| classify_attachment(&file.name, mime).is_seen());
        let chip = AttachmentChipView {
            part: given_part(call, file.index),
            name: file.name.clone(),
            picture: is_picture.then_some(PictureView::Loading),
            ..AttachmentChipView::default()
        };
        GivenFileView { file: chip, mime, place }
    };
    files.iter().map(view).collect()
}

/// Says of the files of tasks on `page` where they are in `folder`: `path_of` a run, the id and the name of a file there.
pub fn find_task_files(
    page: &mut ViewProps,
    folder: &CanonicalDirectory,
    path_of: impl Fn(&str, Option<&str>, &str) -> Option<String>,
) {
    let cards = page.timeline.iter_mut().filter_map(|row| match &mut row.item {
        TimelineItemView::ToolCard(card) => Some(card),
        _ => None,
    });
    for given in cards.flat_map(|card| &mut card.given) {
        let GivenPlace::Task { run, id, path } = &mut given.place else { continue };
        *path = path_of(run, id.as_deref(), &given.file.name);
        if let Some(path) = path {
            given.file.url = super::address_in(folder, path);
            given.file.picture = classify_attachment(&given.file.name, "").is_seen().then_some(PictureView::Loading);
        }
    }
}

/// What the page says of `state`. `is_there` says that somebody knows where the file is, so it can go out again.
fn note(state: FileState, is_there: bool) -> FileNote {
    let failed = |fault| match fault {
        ReadingFault::NotRunning => Message::ConversationAttachmentNoReader,
        ReadingFault::TimedOut => Message::ConversationAttachmentTimedOut,
        ReadingFault::Unreadable => Message::ConversationAttachmentUnreadable,
        ReadingFault::Unsaid => Message::ConversationAttachmentReadFailed,
    };
    let again = Some(Message::ConversationReadAttachmentAgain);
    let (words, tone, ask) = match state {
        FileState::Sent => (Message::ConversationAttachmentSent, Some(Tone::Success), None),
        FileState::Read => (Message::ConversationAttachmentRead, Some(Tone::Success), None),
        FileState::Kept => (Message::ConversationAttachmentKept, None, None),
        FileState::Waits => (Message::ConversationAttachmentWaits, None, None),
        FileState::Blank => (Message::ConversationAttachmentBlank, Some(Tone::Warning), None),
        FileState::NotRead => {
            (Message::ConversationAttachmentNotRead, Some(Tone::Warning), Some(Message::ConversationAskToRead))
        }
        FileState::Failed(fault) => (failed(fault), Some(Tone::Danger), again),
    };
    FileNote { words, tone, ask: ask.filter(|_| is_there) }
}

/// Puts on the files of `page`, which shows the chat of `timeline`, what is `known` of them.
pub fn show_files(page: &mut ViewProps, timeline: Option<&SessionTimeline>, known: KnownFiles<'_>) {
    for row in &mut page.timeline {
        let TimelineItemView::Attachment(file) = &mut row.item else { continue };
        let sent = timeline.and_then(|timeline| Some((timeline, timeline.attached(&row.message, &row.part)?)));
        file.note = sent.and_then(|(timeline, sent)| {
            let reader = sent.reader.zip(known.readers).and_then(|(reader, readers)| readers.get(reader).copied());
            Some(note(timeline.file_state(&row.message, sent, reader)?, sent.may_go_again()))
        });
    }
    for file in page.files_mut() {
        let Some(look) = known.looks.look(file.id()) else { continue };
        file.size = file.size.or(look.bytes);
        if file.picture.is_some() {
            let shown = look
                .picture
                .as_ref()
                .map(|small| PictureView::Shown { picture: picture(&small.picture), size: small.size });
            file.picture = Some(shown.unwrap_or(PictureView::Unseen));
        }
    }
}

fn picture(picture: &codepuppy_preview::Picture) -> Picture {
    Picture { width: picture.width, height: picture.height, rgba: picture.rgba.clone() }
}

/// The picture of `page` that is `looked` at large, with the pixels it has small until the others are there. `None` when
/// it is not there to see.
pub fn large_picture(page: &ViewProps, looked: &LargePicture) -> Option<LargePictureView> {
    let file = page.file(looked.name())?;
    let Some(PictureView::Shown { picture: small, size }) = &file.picture else { return None };
    let picture = looked.picture().map_or_else(|| small.clone(), |large| picture(&large.picture));
    Some(LargePictureView { name: file.name.clone(), picture, size: *size, bytes: file.size })
}

/// How a picture gets to the model, as the page has it.
pub const fn picture_route(route: ImageRoute) -> PictureRoute {
    match route {
        ImageRoute::Native => PictureRoute::Seen,
        ImageRoute::Cloud => PictureRoute::Told,
        ImageRoute::None => PictureRoute::Unseen,
        ImageRoute::Unknown => PictureRoute::Unsure,
    }
}
