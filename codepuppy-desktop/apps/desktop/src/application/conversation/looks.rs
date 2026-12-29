//! What the page of a chat shows of the files in it besides their names: how large they are, the pictures small and one
//! of them large, and what became of those the assistant was to read. What is due [`ShownFiles`] and [`FileReaders`] say.
//! A file is read off the frame, and one that went out is asked of the engine, which has it as it was sent.

use codepuppy_engine::reader_states;
use codepuppy_engine::sidecar_wire::CloudAccessState;
use codepuppy_platform::network::cloud::attachment::{attachment_bytes, attachment_path, attachment_size};
use codepuppy_platform::svg::draw_svg;
use codepuppy_preview::{FileLook, PictureRoom, ShownFile, decode_small};
use codepuppy_ui::I18nCatalog;
use feature_conversation::{AttachmentChipView, ChipStatus, ViewProps};

use super::*;
use crate::shell::SystemAsk;

/// The rooms a picture is seen in small, over the text and in a message, and the one it is seen in large: at two pixels a
/// point.
const SMALL: [PictureRoom; 2] = [PictureRoom::Covered(112, 112), PictureRoom::Whole(480, 360)];
const LARGE: [PictureRoom; 1] = [PictureRoom::Whole(1196, 2400)];

/// What is in a file, read off the frame.
pub(in crate::application) type Content = Box<dyn FnOnce() -> Option<Vec<u8>> + Send>;

impl ConversationScope {
    pub(in crate::application) fn connectors_changed(&mut self) {
        self.readers.changed();
    }
}

impl HostCore {
    /// Puts on `page`, which `state` shows, what is known of its files. `models` are those of its chat.
    pub(super) fn show_files(&self, page: &mut ViewProps, state: &WindowState, models: &ModelsSnapshot) {
        let own = &self.conversation;
        let timeline = page.session.clone().and_then(|session| own.snapshot().timeline(&session));
        let running = self.engine_reachable().then(|| self.server.generation());
        let readers = page.folder.as_ref().and_then(|folder| own.readers.stand_in(folder, running));
        let known = conversation_binding::KnownFiles { looks: &own.files, readers };
        conversation_binding::show_files(page, timeline, known);
        if page.attachments.iter().any(|file| file.picture.is_some()) {
            let is_signed_in = || self.cloud.host().access(self.account.epoch()).state != CloudAccessState::LoggedOut;
            page.picture_route = conversation_binding::picture_route(models.image_route(is_signed_in));
        }
        let looked = state.parts.conversation().looks_at.as_ref();
        page.looks_at = looked.and_then(|looked| conversation_binding::large_picture(page, looked));
    }

    /// Has what the windows show of files looked up, as far as nobody knows it: one file after the other, and where
    /// their readers stand in one folder.
    pub(in crate::application) fn follow_looks(&mut self) {
        let drawn: Vec<Arc<Presented>> = self.windows.values().filter_map(|state| state.presented.clone()).collect();
        let pages: Vec<&ViewProps> = drawn.iter().filter_map(|drawn| drawn.page.as_ref()?.conversation()).collect();
        if self.conversation.readers.go_by(self.server.generation()) {
            // This one may have what that before it had not.
            self.conversation.files.retry();
        }
        self.look_at_next_file(&pages);
        self.ask_about_readers(&pages);
    }

    fn look_at_next_file(&mut self, pages: &[&ViewProps]) {
        let is_reachable = self.server.engine().is_some() && self.engine_reachable();
        let files = pages.iter().flat_map(|page| page.files().map(move |file| (*page, file)));
        let shown = files.map(|(page, file)| ShownFile {
            name: file.id(),
            before: &file.url,
            is_picture: file.picture.is_some(),
            is_unsure: file.status == ChipStatus::Reading,
            is_in_reach: is_reachable || self.address_of(page, file).is_some(),
        });
        let shown: Vec<ShownFile<'_>> = shown.collect();
        let Some(name) = self.conversation.files.follow(&shown) else { return };
        let found = pages.iter().find_map(|page| Some((*page, page.files().find(|file| file.id() == name)?)));
        let look: Option<Box<dyn FnOnce() -> Option<FileLook> + Send>> = found.and_then(|(page, file)| {
            if file.picture.is_none() {
                let url = file.url.clone();
                return Some(Box::new(move || Some(FileLook { bytes: attachment_size(&url), picture: None })) as _);
            }
            let content = self.content_of(page, file)?;
            Some(Box::new(move || Some(FileLook::of_picture(&content()?, &SMALL, draw_svg))) as _)
        });
        let (read, unread) = (name.clone(), name.clone());
        let submitted = look.is_some_and(|look| {
            let work = move || -> Settle<ConversationScope> {
                let look = look().unwrap_or_default();
                Box::new(move |own, _, _| {
                    own.files.is_read(read, look);
                    None
                })
            };
            let work = Job::on(LaneName::Files, work).within(&[]).lost_untold();
            self.submit(work.if_lost(move |own, _, _| own.files.forget(&unread))).is_ok()
        });
        if !submitted {
            // The next frame tries again.
            self.conversation.files.forget(&name);
        }
    }

    /// The address that has what is in `file` of `page`, or where it is on this computer. `None` for one only the engine
    /// has as it was sent.
    fn address_of<'a>(&'a self, page: &'a ViewProps, file: &'a AttachmentChipView) -> Option<&'a str> {
        if !file.url.is_empty() {
            return Some(&file.url);
        }
        let part = file.part.as_ref()?;
        let row = page.timeline.iter().find(|row| row.part == *part)?;
        self.conversation.snapshot().timeline(page.session.as_ref()?)?.attached(&row.message, part)?.as_sent()
    }

    /// What reads `file` of `page`; `None` when nobody can now.
    fn content_of(&self, page: &ViewProps, file: &AttachmentChipView) -> Option<Content> {
        if let Some(url) = self.address_of(page, file).map(str::to_owned) {
            return Some(Box::new(move || attachment_bytes(&url, MAX_ATTACHMENT_BYTES)));
        }
        let part = file.part.as_ref()?;
        self.stored_file(page.session.as_ref()?, page.message_of(part)?, part)
    }

    /// What asks the engine for the file `part` of `message` in `session`: one that went out with it, or that a call of it
    /// gave.
    pub(in crate::application) fn stored_file(
        &self,
        session: &SessionId,
        message: &MessageId,
        part: &PartId,
    ) -> Option<Content> {
        let given = self.conversation.snapshot().timeline(session).and_then(|chat| chat.given(message, part));
        let given = given.map(|(call, file)| (call.clone(), file.index));
        let (session, message, part) = (session.clone(), message.clone(), part.clone());
        let (engine, generation) = (self.server.engine().cloned()?, self.server.generation());
        Some(Box::new(move || {
            let file = engine.glance(generation, |connection| match &given {
                Some((call, index)) => connection.given_file(&session, &message, (call, *index), MAX_ATTACHMENT_BYTES),
                None => connection.sent_file(&session, &message, &part, MAX_ATTACHMENT_BYTES),
            });
            file?.ok().flatten()
        }))
    }

    /// Asks the engine where the readers stand, for a page with a file that waits for one or was not read.
    fn ask_about_readers(&mut self, pages: &[&ViewProps]) {
        let Some(engine) = self.server.engine().cloned().filter(|_| self.engine_reachable()) else { return };
        let folders = pages.iter().filter(|page| page.has_unread_files()).filter_map(|page| page.folder.as_ref());
        let Some(folder) = self.conversation.readers.next(folders) else { return };
        let (generation, asked) = (self.server.generation(), folder.clone());
        let ask = move || -> Settle<ConversationScope> {
            let listed = engine.glance(generation, |connection| connection.connectors(&folder).ok()).flatten();
            Box::new(move |own, standing, _| {
                if let Some(listed) = listed.filter(|_| standing.is_current()) {
                    own.readers.told(folder, reader_states(&listed));
                }
                None
            })
        };
        if self.submit(Job::on(LaneName::Engine, ask).lost_untold()).is_err() {
            self.conversation.readers.forget(&asked);
        }
    }

    /// Shows the picture the page of `window` calls `id` large, at first with the pixels of the small one.
    pub(super) fn open_picture(&mut self, window: WindowId, id: String) -> Result<(), HostError> {
        let drawn = self.windows.get(&window).ok_or(HostError::UnknownWindow)?.presented.clone();
        let page = drawn.as_ref().and_then(|drawn| drawn.page.as_ref()?.conversation());
        let file = page.and_then(|page| Some((page, page.files().find(|file| file.id() == id)?)));
        let content = file.and_then(|(page, file)| self.content_of(page, file));
        self.look_at(window, Some(LargePicture::of(id.clone())))?;
        let Some(content) = content else { return Ok(()) };
        let decode = move || -> Settle<ConversationScope> {
            let picture = content().and_then(|content| decode_small(&content, &LARGE, draw_svg));
            Box::new(move |own, _, _| {
                if let Some(looked) = own.window(window).and_then(|part| part.looks_at.as_mut()) {
                    looked.is_read(&id, picture);
                }
                None
            })
        };
        // The small one is there where no lane has room for it.
        self.submit(Job::on(LaneName::Files, decode).within(&[]).lost_untold()).ok();
        Ok(())
    }

    pub(super) fn look_at(&mut self, window: WindowId, looked: Option<LargePicture>) -> Result<(), HostError> {
        let mut own = self.own::<ConversationScope>();
        own.window(window).ok_or(HostError::UnknownWindow)?.looks_at = looked;
        self.windows.redraw(window);
        Ok(())
    }

    /// The user wants the assistant to read the file `part` of `message` in the chat of `window`, once more or at all: the
    /// composer asks for that, with the file, behind what is written there. The user sends it.
    pub(super) fn ask_to_read(
        &mut self,
        window: WindowId,
        message: &MessageId,
        part: &PartId,
    ) -> Result<(), HostError> {
        let key = self.draft_key(window).ok_or(HostError::NoChatSession)?;
        let folder = self.chat_folder(window).cloned().ok_or(HostError::NoWorkspace)?;
        let timeline = key.session.as_ref().and_then(|session| self.conversation.snapshot().timeline(session));
        let file = timeline.and_then(|timeline| timeline.attached(message, part));
        let file = file.and_then(|file| file.again(|path| conversation_binding::address_in(&folder, path)));
        // The chat may have been taken back to before it.
        let Some(path) = file.and_then(|file| attachment_path(&file.url)) else { return Ok(()) };
        let locale = self.windows.get(&window).ok_or(HostError::UnknownWindow)?.summary.locale;
        let words = I18nCatalog::new(locale).filled(Message::ConversationReadRequest, &name_of(&path));
        self.attach_file(window, key.clone(), path, String::new())?;
        self.conversation.session.apply(codepuppy_session::Command::AddToDraft { key, words })?;
        self.windows.ask_system(window, SystemAsk::Focus(feature_conversation::COMPOSER));
        Ok(())
    }
}
