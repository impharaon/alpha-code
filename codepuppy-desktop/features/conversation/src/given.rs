//! The files the calls of a turn gave and those the tasks of the cloud made for it, under its answer: each with its
//! picture small, if it is one. A press shows it beside the chat.

use codepuppy_contracts::entities::{MessageId, PartId, PreviewResourceRef};
use codepuppy_ui::components::{Picture, ProducedFile, Stack};
use codepuppy_ui::{I18nCatalog, Message, Node};

use crate::steps::link_to;
use crate::turns::{item_key, mark};
use crate::{
    AttachmentChipView, FeatureAction, GIVEN, PictureView, TimelineItemView, TimelineRowView, ToolCardView, ViewProps,
};

/// A file a call gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GivenFileView {
    /// What it goes by, is called and looks like.
    pub file: AttachmentChipView,
    /// Its media type, where the call says it.
    pub mime: Option<String>,
    pub place: GivenPlace,
}

/// Where a file is that a call gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GivenPlace {
    /// In the answer of the call.
    Call,
    /// Among the files of the task `run` of the cloud, which calls it `id`: at `path` in the folder of the chat, once it is
    /// saved there.
    Task { run: String, id: Option<String>, path: Option<String> },
}

impl GivenFileView {
    /// What kind of file it is, in the words of the released client (`mediaLabelOf` in `cards/tool-card-model.ts`).
    fn kind(&self) -> String {
        match self.mime.as_deref() {
            Some("application/pdf") => return String::from("PDF"),
            Some(mime) if mime.starts_with("image/") => return mime["image/".len()..].to_uppercase(),
            _ => {}
        }
        let ending = self.file.name.rsplit_once('.').filter(|(name, _)| !name.is_empty());
        ending.map_or_else(|| String::from("FILE"), |(_, ending)| ending.to_uppercase())
    }

    /// What shows it beside the chat. `None` for one that is not saved.
    fn opens(&self, message: &MessageId) -> Option<FeatureAction> {
        match &self.place {
            GivenPlace::Call => {
                let (message_id, part_id) = (message.clone(), self.file.part.clone()?);
                Some(FeatureAction::OpenPreview(PreviewResourceRef::RichBlock { message_id, part_id }))
            }
            GivenPlace::Task { path, .. } => path.as_deref().map(|path| FeatureAction::OpenLink(link_to(path))),
        }
    }

    /// Whether both are the same file of the same task: whoever asks about a task again hears of the same files.
    fn is_of_the_same_task(&self, other: &GivenFileView) -> bool {
        match (&self.place, &other.place) {
            (GivenPlace::Task { run, id, .. }, GivenPlace::Task { run: other_run, id: other_id, .. }) => {
                run == other_run && id == other_id && self.file.name == other.file.name
            }
            _ => false,
        }
    }
}

const fn card(row: &TimelineRowView) -> Option<&ToolCardView> {
    match &row.item {
        TimelineItemView::ToolCard(card) => Some(card),
        _ => None,
    }
}

impl ViewProps {
    /// The message that `part` belongs to: a row of the page, or a file one of its calls gave.
    pub fn message_of(&self, part: &PartId) -> Option<&MessageId> {
        let gave = |row: &TimelineRowView| {
            card(row).is_some_and(|card| card.given.iter().any(|given| given.file.part.as_ref() == Some(part)))
        };
        self.timeline.iter().find(|row| row.part == *part || gave(row)).map(|row| &row.message)
    }

    /// Whether it shows files of tasks of the cloud, which are found in the folder of the chat.
    pub fn has_files_of_tasks(&self) -> bool {
        let is_of_task = |given: &GivenFileView| matches!(given.place, GivenPlace::Task { .. });
        self.timeline.iter().filter_map(card).any(|card| card.given.iter().any(is_of_task))
    }
}

/// The files the calls among `rows` gave, those of a task once.
pub(crate) fn node(key: &str, rows: &[&TimelineRowView], catalog: &I18nCatalog) -> Option<Node> {
    let mut shown: Vec<&GivenFileView> = Vec::new();
    let mut lines: Vec<Node> = Vec::new();
    for (row, card) in rows.iter().filter_map(|row| Some((row, card(row)?))) {
        for (index, given) in card.given.iter().enumerate() {
            if shown.iter().any(|other| other.is_of_the_same_task(given)) {
                continue;
            }
            shown.push(given);
            let picture: Option<Picture> = match &given.file.picture {
                Some(PictureView::Shown { picture, .. }) => Some(picture.clone()),
                _ => None,
            };
            let name = given.file.name.clone();
            let line = ProducedFile::new(format!("{}:given-{index}", item_key(&row.part)), name.clone());
            let line = line.handed(given.kind(), picture);
            lines.push(match given.opens(&row.message) {
                Some(_) => {
                    let line = line.label(catalog.filled(Message::ConversationTurnFilesOpen, &name));
                    line.press((GIVEN, mark(&row.part) | index)).into()
                }
                None => line.into(),
            });
        }
    }
    (!lines.is_empty()).then(|| Stack::column(format!("{key}:given")).gap(6).children(lines).into())
}

/// What the press on the file `index` of those that `row` gave asks for.
pub(crate) fn pressed(row: &TimelineRowView, index: usize) -> Option<FeatureAction> {
    card(row)?.given.get(index)?.opens(&row.message)
}
