//! The files that go with a message, over the text of the composer and in the message once it was sent: each says how it
//! gets to the model, and then what became of it. A picture is there to see, and opens large.

use codepuppy_contracts::entities::PartId;
use codepuppy_ui::components::{
    AttachedPicture, AttachmentChip, AttachmentState, Picture, PictureDialog, PicturePlace, PictureRoute,
};
use codepuppy_ui::{I18nCatalog, Message, Node, Tone, UiIntent};

use crate::turns::{keyed, marked};
use crate::{ATTACHED_FILES, FeatureAction, TimelineItemView, TimelineRowView, ViewProps};

/// The pictures over the text, each by its place among the files there.
const ATTACHED_PICTURES: &str = "conversation/attached-pictures";
/// The pictures of the messages, each by its mark.
const PICTURES: &str = "conversation/pictures";
/// The words that ask the assistant to read a file of a message.
const ASK_TO_READ: &str = "conversation/ask-to-read";
/// The picture that is looked at large.
pub const LARGE_PICTURE: &str = "conversation/large-picture";
const CLOSE_PICTURE_COMMAND: &str = "conversation.picture.close";

/// What a file is at before it is sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChipStatus {
    /// Nothing is pending.
    #[default]
    Plain,
    Reading,
    /// An audio or video transcript is being made (#233).
    Transcribing,
    TranscriptReady,
    /// The transcript failed; the file is still sent as is.
    TranscriptFailed,
}

/// What there is to see of a picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PictureView {
    /// Its pixels are on their way.
    Loading,
    /// Pixels for it, and how wide and high it is.
    Shown { picture: Picture, size: (u32, u32) },
    /// They cannot be had: it looks like any other file.
    Unseen,
}

/// What became of a file that was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileNote {
    pub words: Message,
    /// The sign before the words; none while nothing came of it yet.
    pub tone: Option<Tone>,
    /// The words that ask the assistant to read it, where that helps.
    pub ask: Option<Message>,
}

/// One attached file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttachmentChipView {
    /// The address it was attached by. Empty once its message arrived.
    pub url: String,
    /// What it is of its message; `None` while it stands over the text.
    pub part: Option<PartId>,
    pub name: String,
    pub status: ChipStatus,
    /// How many bytes it has; `None` while nobody knows.
    pub size: Option<u64>,
    /// `None` for a file that is no picture.
    pub picture: Option<PictureView>,
    /// How it gets to the model. `None` for a picture, of which the line under the text says it.
    pub way: Option<Message>,
    pub note: Option<FileNote>,
}

impl AttachmentChipView {
    /// What tells it from the other files of the pages.
    pub fn id(&self) -> &str {
        self.part.as_ref().map_or(&self.url, PartId::as_str)
    }

    /// Whether the model gets it as a picture. A drawing goes to it as text.
    const fn goes_as_picture(&self) -> bool {
        self.picture.is_some() && self.way.is_none()
    }

    fn is_seen(&self) -> bool {
        matches!(self.picture, Some(PictureView::Loading | PictureView::Shown { .. }))
    }
}

/// The picture that is looked at large.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LargePictureView {
    pub name: String,
    pub picture: Picture,
    /// How wide and high it is.
    pub size: (u32, u32),
    pub bytes: Option<u64>,
}

/// How large a file is, in the words of the released client.
fn size_words(bytes: u64) -> String {
    const MEGABYTE: u64 = 1024 * 1024;
    match bytes {
        MEGABYTE.. => format!("{:.1} MB", bytes as f64 / MEGABYTE as f64),
        _ => format!("{} KB", ((bytes + 512) / 1024).max(1)),
    }
}

impl ViewProps {
    /// Every file the page shows: over the text, of the messages that are on their way and that arrived, and those the
    /// calls gave.
    pub fn files(&self) -> impl Iterator<Item = &AttachmentChipView> {
        let arrived = self.timeline.iter().flat_map(|row| {
            let (sent, given) = match &row.item {
                TimelineItemView::Attachment(file) => (Some(file), None),
                TimelineItemView::ToolCard(card) => (None, Some(card.given.iter().map(|given| &given.file))),
                _ => (None, None),
            };
            sent.into_iter().chain(given.into_iter().flatten())
        });
        self.attachments.iter().chain(self.sending.iter().flat_map(|sending| &sending.attachments)).chain(arrived)
    }

    /// The file it calls `id`.
    pub fn file(&self, id: &str) -> Option<&AttachmentChipView> {
        self.files().find(|file| file.id() == id)
    }

    /// Whether a file of a message waits for its reader, or was not read.
    pub fn has_unread_files(&self) -> bool {
        self.files().filter_map(|file| file.note.as_ref()).any(|note| note.tone != Some(Tone::Success))
    }

    pub fn files_mut(&mut self) -> impl Iterator<Item = &mut AttachmentChipView> {
        let arrived = self.timeline.iter_mut().flat_map(|row| {
            let (sent, given) = match &mut row.item {
                TimelineItemView::Attachment(file) => (Some(file), None),
                TimelineItemView::ToolCard(card) => (None, Some(card.given.iter_mut().map(|given| &mut given.file))),
                _ => (None, None),
            };
            sent.into_iter().chain(given.into_iter().flatten())
        });
        let sending = self.sending.iter_mut().flat_map(|sending| &mut sending.attachments);
        self.attachments.iter_mut().chain(sending).chain(arrived)
    }
}

/// `file`, which is a picture, at `key`: `press` opens it as soon as it is there.
fn picture(
    key: String,
    file: &AttachmentChipView,
    press: (&'static str, usize),
    catalog: &I18nCatalog,
) -> AttachedPicture {
    let new = AttachedPicture::new(key.clone(), file.name.clone());
    let Some(PictureView::Shown { picture, size }) = &file.picture else { return new };
    let words = catalog.filled(Message::ConversationPictureOpen, &file.name);
    new.picture(picture.clone(), *size).open(format!("{key}:open"), words, press)
}

/// The files over the text of the composer.
pub(crate) fn attached(props: &ViewProps, catalog: &I18nCatalog) -> Vec<Node> {
    let files = props.attachments.iter().enumerate().map(|(index, file)| {
        let key = format!("{ATTACHED_FILES}#{index}");
        let remove = (format!("{key}:remove"), Message::ConversationRemoveAttachment, (ATTACHED_FILES, index));
        if file.is_seen() {
            let route = file.goes_as_picture().then_some(props.picture_route);
            let picture = picture(key, file, (ATTACHED_PICTURES, index), catalog).route(route);
            return picture.remove(remove.0, remove.1, remove.2).into();
        }
        let (state, detail) = match file.status {
            ChipStatus::Plain => (AttachmentState::Ready, file.way),
            ChipStatus::Reading => (AttachmentState::Busy, Some(Message::ConversationAttachmentLoading)),
            ChipStatus::Transcribing => (AttachmentState::Busy, Some(Message::ConversationTranscriptLoading)),
            ChipStatus::TranscriptReady => (AttachmentState::Ready, Some(Message::ConversationTranscriptReady)),
            ChipStatus::TranscriptFailed => (AttachmentState::Ready, Some(Message::ConversationTranscriptFailed)),
        };
        let chip = AttachmentChip::new(key, file.name.clone()).state(state).size(file.size.map(size_words));
        chip.detail(detail).remove(remove.0, remove.1, remove.2).into()
    });
    files.collect()
}

/// How the pictures over the text get to the model, in words.
pub(crate) fn route(props: &ViewProps, catalog: &I18nCatalog) -> Option<(PictureRoute, String)> {
    let count = props.attachments.iter().filter(|file| file.goes_as_picture()).count();
    let words = match props.picture_route {
        PictureRoute::Seen => Message::ConversationPicturesSeen,
        PictureRoute::Told => Message::ConversationPicturesTold,
        PictureRoute::Unseen => Message::ConversationPicturesUnseen,
        PictureRoute::Unsure => Message::ConversationPicturesUnsure,
    };
    (count > 0).then(|| (props.picture_route, catalog.filled(words, &count.to_string())))
}

/// A file as it stands in the message it went with. `can_ask` says whether the next message can be changed.
fn sent(file: &AttachmentChipView, place: PicturePlace, can_ask: bool, catalog: &I18nCatalog) -> Node {
    let key = keyed("item", file.id());
    if file.is_seen() {
        return picture(key, file, (PICTURES, marked(file.id())), catalog).place(place).into();
    }
    let chip = AttachmentChip::new(key.clone(), file.name.clone()).sent();
    let size = file.size.map(size_words);
    let Some(note) = file.note else { return chip.size(size).detail(file.way).into() };
    let has_failed = note.tone == Some(Tone::Danger);
    let state = if has_failed { AttachmentState::Failed } else { AttachmentState::Ready };
    let chip = chip.state(state).mark(note.tone).detail(note.words);
    // How large it is matters where it got to the model.
    let chip = chip.size(size.filter(|_| note.tone == Some(Tone::Success)));
    match note.ask.filter(|_| can_ask) {
        Some(ask) => chip.way(format!("{key}:ask"), ask, (ASK_TO_READ, marked(file.id()))).into(),
        None => chip.into(),
    }
}

/// The files of one message: its pictures, and the others.
pub(crate) fn of_message(
    files: &[&AttachmentChipView],
    can_ask: bool,
    catalog: &I18nCatalog,
) -> (Vec<Node>, Vec<Node>) {
    let (pictures, others): (Vec<&AttachmentChipView>, Vec<_>) = files.iter().partition(|file| file.is_seen());
    let place = if pictures.len() == 1 { PicturePlace::Alone } else { PicturePlace::Among };
    let nodes = |files: Vec<&AttachmentChipView>| {
        files.into_iter().map(|file| sent(file, place, can_ask, catalog)).collect::<Vec<_>>()
    };
    (nodes(pictures), nodes(others))
}

/// A file the assistant gave.
pub(crate) fn given(file: &AttachmentChipView, catalog: &I18nCatalog) -> Node {
    sent(file, PicturePlace::Alone, false, catalog)
}

/// The picture that is looked at, over the page.
pub(crate) fn large(props: &ViewProps) -> Option<Node> {
    let large = props.looks_at.as_ref()?;
    let (width, height) = large.size;
    let size = large.bytes.map(|bytes| format!(" · {}", size_words(bytes))).unwrap_or_default();
    let dialog = PictureDialog::new(LARGE_PICTURE, large.name.clone(), large.picture.clone(), large.size);
    Some(dialog.caption(format!("{width} × {height}{size}")).close(CLOSE_PICTURE_COMMAND).into())
}

/// What a press on a file asks for.
pub(crate) fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let open = |file: &AttachmentChipView| {
        let is_there = matches!(file.picture, Some(PictureView::Shown { .. }));
        is_there.then(|| FeatureAction::OpenPicture(file.id().to_owned()))
    };
    match intent {
        UiIntent::Command(CLOSE_PICTURE_COMMAND) => props.looks_at.as_ref().map(|_| FeatureAction::ClosePicture),
        UiIntent::Choose { listbox: ATTACHED_FILES, index } => {
            props.attachments.get(index).map(|file| FeatureAction::RemoveAttachment(file.url.clone()))
        }
        UiIntent::Choose { listbox: ATTACHED_PICTURES, index } => props.attachments.get(index).and_then(open),
        UiIntent::Choose { listbox: PICTURES, index } => {
            props.files().find(|file| file.part.is_some() && marked(file.id()) == index).and_then(open)
        }
        UiIntent::Choose { listbox: ASK_TO_READ, index } => match props.pressed(index)?.0 {
            TimelineRowView {
                message,
                part,
                item: TimelineItemView::Attachment(AttachmentChipView { note: Some(FileNote { ask: Some(_), .. }), .. }),
                ..
            } if !props.moving => Some(FeatureAction::AskToRead { message: message.clone(), part: part.clone() }),
            _ => None,
        },
        _ => None,
    }
}
