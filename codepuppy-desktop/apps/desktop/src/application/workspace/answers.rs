//! What an answer shows beside its words. Its blocks can be open by themselves in the preview: the history of a pane
//! names them, and their text is kept here, so that one is there again whatever became of the chat it is from. Its
//! numbers and pictures are saved as files.

use std::rc::Rc;

use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::GivenFrom;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::picture_name;
use codepuppy_platform::system::files::{CopyPlace, save_bytes_with};
use codepuppy_ui::components::drawings::Drawings;
use codepuppy_ui::components::markdown_table;
use codepuppy_ui::{I18nCatalog, Message};

use super::*;
use crate::application::use_cases::HostEffect;
use crate::bindings::drawings::WindowDrawings;
use crate::shell::SystemAsk;

/// The texts, by what the resources say of them.
#[derive(Default)]
pub(super) struct AnswerBlocks(BTreeMap<Sha256Digest, Arc<str>>);

impl AnswerBlocks {
    /// What tells the kind of the block `resource` names, and the text that is shown of it.
    pub(super) fn text_of(&self, resource: &PreviewResourceRef) -> Option<(codepuppy_preview::ContentFacts, String)> {
        let PreviewResourceRef::AnswerBlock { info, digest } = resource else { return None };
        let (facts, text) = codepuppy_preview::answer_block(info, self.0.get(digest)?);
        Some((facts, text.into_owned()))
    }
}

/// The file a call gave that `resource` names: the chat it is in, and what tells its kind.
pub(super) fn given_in<'a>(
    session: &'a codepuppy_session::Snapshot,
    resource: &PreviewResourceRef,
) -> Option<(&'a SessionId, codepuppy_preview::ContentFacts)> {
    let PreviewResourceRef::RichBlock { message_id, part_id } = resource else { return None };
    let (chat, _, file) = session.given(message_id, part_id)?;
    // What a task made is a file of the folder.
    let GivenFrom::Call { mime } = &file.from else { return None };
    let (name, claimed_media_type) = (file.name.clone(), Some(mime.clone()));
    Some((chat, codepuppy_preview::ContentFacts { name, claimed_media_type, ..Default::default() }))
}

impl HostCore {
    /// What reads the file of a call that `resource` names.
    pub(super) fn given_source(&self, resource: &PreviewResourceRef) -> Option<PreviewSource> {
        let PreviewResourceRef::RichBlock { message_id, part_id } = resource else { return None };
        let (chat, _) = given_in(self.conversation.snapshot(), resource)?;
        let content = self.stored_file(chat, message_id, part_id)?;
        Some(Box::new(move |_, cancel| {
            let content = content().ok_or(codepuppy_preview::PreviewReadError::NotFound)?;
            let part = codepuppy_preview::ReadPart { chunks: vec![content], more: false, ..Default::default() };
            Ok((!cancel.is_cancelled()).then_some(part))
        }))
    }

    /// Has the system ask where the numbers of a table or a chart go: the one in the answer `text` whose button sent
    /// `number`.
    pub(in crate::application) fn save_answer_table(
        &mut self,
        window: WindowId,
        text: &str,
        number: usize,
    ) -> Result<(), HostError> {
        let locale = self.windows.get(&window).ok_or(HostError::UnknownWindow)?.summary.locale;
        if let Some((name, text)) = markdown_table(text, number, &I18nCatalog::new(locale)) {
            self.windows.ask_system(window, SystemAsk::SaveText { name, text, failed: Message::AnswerTableNotSaved });
        }
        Ok(())
    }

    /// Has the system ask where the file of the picture at `address` goes, as the page shows that now. It is there first,
    /// so that the user is asked by its right name.
    pub(in crate::application) fn save_answer_picture(
        &mut self,
        window: WindowId,
        address: String,
    ) -> Result<(), HostError> {
        let locale = self.windows.get(&window).ok_or(HostError::UnknownWindow)?.summary.locale;
        let not_loaded = || HostError::OperationRefused(Message::AnswerPictureNotLoaded);
        let desk = self.workspace.drawings().cloned().ok_or_else(not_loaded)?;
        let (seen, otherwise) = (desk.seen(&address), I18nCatalog::new(locale).text(Message::AnswerPicture).to_owned());
        let asks =
            move |file: Arc<[u8]>| SystemAsk::SavePicture { name: picture_name(&address, &file, &otherwise), file };
        if let Some(file) = seen.file.clone() {
            self.windows.ask_system(window, asks(file));
            return Ok(());
        }
        let load = move || -> Settle<WorkspaceScope> {
            let asks = desk.saved(seen).map(asks);
            Box::new(move |_, _, effects| {
                let Some(ask) = asks else { return Some(not_loaded()) };
                effects.raise(HostEffect::AskSystem { window, ask });
                None
            })
        };
        self.submit(Job::on(LaneName::Folder, load).asked_in(window).within(&[])).map_err(HostError::from)
    }

    /// Opens a block of an answer by itself in the preview of `window`: `source`, with the words `info` after its
    /// fence. One that is open stays where it is.
    pub(in crate::application) fn open_answer_block(
        &mut self,
        window: WindowId,
        info: String,
        source: &str,
    ) -> Result<(), HostError> {
        let digest = codepuppy_platform::crypto::sha256(source.as_bytes());
        self.workspace.answers.0.insert(digest, source.into());
        let opened = self.show_preview(window, PreviewResourceRef::AnswerBlock { info, digest });
        // Those no history leads to any more go.
        let panes = self.workspace.previews.service.snapshot().panes;
        let named: BTreeSet<Sha256Digest> = panes
            .iter()
            .flat_map(|pane| &pane.history)
            .filter_map(|entry| match &entry.resource {
                PreviewResourceRef::AnswerBlock { digest, .. } => Some(*digest),
                _ => None,
            })
            .collect();
        self.workspace.answers.0.retain(|digest, _| named.contains(digest));
        opened?;
        self.switch_surface(window, Surface::Workspace);
        Ok(())
    }

    /// Plays the recording in the preview of `window` from `seconds` on, where the user sees it.
    pub(in crate::application) fn play_from(&mut self, window: WindowId, seconds: u32) -> Result<(), HostError> {
        self.switch_surface(window, Surface::Workspace);
        self.show_preview_page(window)?;
        self.preview(codepuppy_preview::Command::PlayFrom { window, seconds }).map(drop)
    }
}

impl DesktopHost {
    /// Who has the formulas and diagrams of `window` drawn and its pictures loaded; `None` where nobody does, and what
    /// is written is shown.
    pub(crate) fn drawings(&self, window: WindowId) -> Option<Rc<dyn Drawings>> {
        let desk = self.core.borrow().workspace.drawings().cloned()?;
        Some(Rc::new(WindowDrawings { desk, window }))
    }

    /// The user said where the picture `file` goes, in a dialog of `window`.
    pub(crate) fn save_picture(&self, window: WindowId, place: PathBuf, file: Arc<[u8]>) {
        let place = CopyPlace::chosen_now(place);
        let store = self.core.borrow().cloud.file_store();
        let save = move || -> Settle<WorkspaceScope> {
            let saved = save_bytes_with(&file, &place, Some(store.as_ref())).map_err(|failure| match failure {
                SystemFailure::Taken => Message::WorkspaceFileCopyTaken,
                _ => Message::AnswerPictureNotSaved,
            });
            Box::new(move |_, _, _| saved.err().map(HostError::OperationRefused))
        };
        // The user has the file whoever is signed in by then.
        let save = Job::on(LaneName::Folder, save).asked_in(window).within(&[]);
        let queued = self.core.borrow_mut().submit(save);
        self.record_intent_result(window, queued.map_err(HostError::from));
    }
}
