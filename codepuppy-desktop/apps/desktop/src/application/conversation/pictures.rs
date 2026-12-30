//! The pictures that stand in the chats: their files are read while a window shows them, off the frame.

use codepuppy_cloud::RunActivity;
use codepuppy_platform::network::cloud::clip::project_clip;
use codepuppy_preview::{MAX_SHELF_BYTES, OnShelf};
use codepuppy_session::{MadePicture, PictureOutcome};
use feature_conversation::{PicturePress, PictureStanding};

use super::*;
use crate::bindings::pictures as binding;

impl ConversationScope {
    /// How it is with `picture` in a chat of `folder`.
    pub(super) fn picture_standing(
        &self,
        picture: &MadePicture,
        folder: Option<&CanonicalDirectory>,
        runs: &[RunActivity],
    ) -> PictureStanding {
        let unsaved = binding::unsaved(picture, runs);
        let file = folder.and_then(|folder| binding::file_of(picture, folder, unsaved.as_ref()));
        let on_shelf = file.as_ref().and_then(|file| self.pictures.get(file));
        binding::standing(picture, file.as_ref(), on_shelf, unsaved.as_ref())
    }

    /// What the call `part` of `message` in `session` had made.
    fn made_picture(&self, session: &SessionId, message: &MessageId, part: &PartId) -> Option<&MadePicture> {
        let message = self.snapshot().timeline(session)?.message(message)?;
        let part = message.parts.iter().find(|one| one.id == *part)?;
        let codepuppy_session::timeline::PartContent::ToolCall(call) = &part.content else { return None };
        call.display.facts.picture.as_deref()
    }

    /// A picture that was not there may have been fetched since.
    pub(in crate::application) fn look_for_pictures_again(&mut self) {
        self.pictures.look_again();
    }
}

impl HostCore {
    /// Has the pictures read that windows show now, and lets go of the others.
    pub(in crate::application) fn follow_pictures(&mut self) {
        let mut shown = BTreeSet::new();
        let mut runs = None;
        for window in self.windows.ids() {
            let Some(state) = self.windows.get(&window) else { continue };
            let page = state.presented.as_ref().and_then(|drawn| drawn.page.as_ref()?.conversation());
            let Some((page, folder)) = page.and_then(|page| Some((page, page.folder.as_ref()?))) else { continue };
            let Some(session) = &page.session else { continue };
            for row in &page.timeline {
                let feature_conversation::TimelineItemView::ToolCard(card) = &row.item else { continue };
                if card.picture.is_none() {
                    continue;
                }
                let made = self.conversation.made_picture(session, &row.message, &row.part);
                let runs = runs.get_or_insert_with(|| self.runs_of_mine());
                shown.extend(
                    made.and_then(|made| binding::file_of(made, folder, binding::unsaved(made, runs).as_ref())),
                );
            }
        }
        for which in self.own::<ConversationScope>().pictures.show(shown) {
            let (asked, lost, refused) = (which.clone(), which.clone(), which);
            let work = move || -> Settle<ConversationScope> {
                let bytes = project_clip(Path::new(asked.folder.as_str()), &asked.path, MAX_SHELF_BYTES);
                let read = OnShelf::of(&asked, bytes.ok().flatten().as_deref());
                Box::new(move |own, _, _| {
                    own.pictures.take(&asked, read);
                    None
                })
            };
            let job = Job::on(LaneName::Files, work).within(&[]).lost_untold();
            let job = job.if_lost(move |own, _, _| {
                own.pictures.take(&lost, OnShelf::Missing);
            });
            if self.submit(job).is_err() {
                self.own::<ConversationScope>().pictures.take(&refused, OnShelf::Missing);
            }
        }
    }
}

impl DesktopHost {
    /// Does what was pressed on the picture of the call `part` in the chat of `window`.
    pub(super) fn picture_action(&self, window: WindowId, part: &PartId, press: PicturePress) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let chat = core.windows.get(&window).and_then(|state| state.chat.clone()).ok_or(HostError::NoChatSession)?;
        let session = chat.session.as_ref().ok_or(HostError::NoChatSession)?;
        let runs = core.runs_of_mine();
        let state = core.windows.get(&window);
        let made = state.and_then(|state| {
            let shown = state.pressed(|drawn| drawn.page.as_ref()?.conversation())?;
            let row = shown.timeline.iter().find(|row| row.part == *part)?;
            let made = core.conversation.made_picture(session, &row.message, part)?;
            let request = match &made.outcome {
                PictureOutcome::Kept { request, .. } => Some(request.clone()),
                _ => None,
            };
            Some((binding::file_of(made, &chat.directory, binding::unsaved(made, &runs).as_ref()), request))
        });
        let Some((file, request)) = made else { return Ok(()) };
        match (press, file, request) {
            (PicturePress::TopUp, ..) => core.open_web(window, feature_account::WebPage::TopUp),
            (PicturePress::FetchAgain, _, Some(request)) => {
                core.fetch_again(&request);
                Ok(())
            }
            (PicturePress::View, Some(file), _) => {
                drop(core);
                let place =
                    PreviewResourceRef::WorkspaceFile { workspace_id: chat.workspace, relative_path: file.path };
                self.open_preview(window, place)
            }
            (PicturePress::SaveCopy, Some(file), _) => core.save_copy(window, file.path),
            (PicturePress::Open, Some(file), _) => core.open_file_of(window, chat.directory, file.path),
            _ => Ok(()),
        }
    }
}
