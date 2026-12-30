//! What the page of a chat shows of the files in it besides their names: how large they are, the pictures small and one
//! of them large, and what became of those the assistant was to read. What is due, and from whom, [`ShownFiles`],
//! [`FileReaders`] and the timeline say. Here a file is read, off the frame, and what was found out is handed back.

use codepuppy_engine::reader_states;
use codepuppy_engine::sidecar_wire::CloudAccessState;
use codepuppy_platform::media_drawer::draw_media;
use codepuppy_platform::network::cloud::attachment::{attachment_bytes, attachment_path, attachment_size};
use codepuppy_preview::{DueLook, FileLook, ShownFile};
use codepuppy_session::timeline::FileSource;
use codepuppy_ui::I18nCatalog;
use feature_conversation::{AttachmentChipView, ChipStatus, ViewProps};

use super::*;
use crate::shell::SystemAsk;

/// What is in a file, read off the frame.
pub(in crate::application) type Content = Box<dyn FnOnce() -> Option<Vec<u8>> + Send>;

impl ConversationScope {
    pub(in crate::application) fn connectors_changed(&mut self) {
        self.readers.changed();
    }

    /// Who has what is in `file` of `page`: its own address, or whom its chat names. `None` for one of no message.
    fn source_of<'a>(&'a self, page: &'a ViewProps, file: &'a AttachmentChipView) -> Option<FileSource<'a>> {
        if !file.url.is_empty() {
            return Some(FileSource::Address(&file.url));
        }
        let part = file.part.as_ref()?;
        Some(self.snapshot().timeline(page.session.as_ref()?)?.source_of(page.message_of(part)?, part))
    }
}

impl Own<'_, ConversationScope> {
    /// `window` is on this picture large, or on none any more.
    pub(super) fn look_at(&mut self, window: WindowId, looked: Option<LargePicture>) -> Result<(), HostError> {
        self.window(window).ok_or(HostError::UnknownWindow)?.looks_at = looked;
        self.redraw(window);
        Ok(())
    }
}

impl HostCore {
    /// Puts on `page`, which `state` shows, what is known of its files. `models` are those of its chat.
    pub(super) fn show_files(&self, page: &mut ViewProps, state: &WindowState, models: &ModelsSnapshot) {
        let own = &self.conversation;
        let timeline = page.session.clone().and_then(|session| own.snapshot().timeline(&session));
        let running = self.server.is_reachable().then(|| self.server.generation());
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
        self.look_at_next_file(&pages);
        self.ask_about_readers(&pages);
    }

    fn look_at_next_file(&mut self, pages: &[&ViewProps]) {
        let is_reachable = self.server.engine().is_some() && self.server.is_reachable();
        let files = pages.iter().flat_map(|page| page.files().map(move |file| (*page, file)));
        let shown = files.map(|(page, file)| ShownFile {
            name: file.id(),
            before: &file.url,
            is_picture: file.picture.is_some(),
            is_unsure: file.status == ChipStatus::Reading,
            is_in_reach: is_reachable
                || matches!(self.conversation.source_of(page, file), Some(FileSource::Address(_))),
        });
        let shown: Vec<ShownFile<'_>> = shown.collect();
        let Some((name, due)) = self.conversation.files.follow(self.server.generation(), &shown) else { return };
        let look: Option<Box<dyn FnOnce() -> Option<FileLook> + Send>> = match due {
            DueLook::SizeAt(url) => {
                Some(Box::new(move || Some(FileLook { bytes: attachment_size(&url), picture: None })))
            }
            DueLook::Picture => {
                let content = pages.iter().find_map(|page| self.content_of(page, &name));
                content.map(|content| Box::new(move || Some(FileLook::of_picture(&content()?, draw_media))) as _)
            }
        };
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

    /// What reads the file `page` calls `id`; `None` when nobody can now.
    fn content_of(&self, page: &ViewProps, id: &str) -> Option<Content> {
        let file = page.file(id)?;
        if let FileSource::Address(url) = self.conversation.source_of(page, file)? {
            let url = url.to_owned();
            return Some(Box::new(move || attachment_bytes(&url, MAX_ATTACHMENT_BYTES)));
        }
        let part = file.part.as_ref()?;
        self.stored_file(page.session.as_ref()?, page.message_of(part)?, part)
    }

    /// What asks the engine for the file `part` of `message` in `session`. `None` for one it is not asked for.
    pub(in crate::application) fn stored_file(
        &self,
        session: &SessionId,
        message: &MessageId,
        part: &PartId,
    ) -> Option<Content> {
        let source = self.conversation.snapshot().timeline(session)?.source_of(message, part);
        let FileSource::Engine(file) = source else { return None };
        let (session, message) = (session.clone(), message.clone());
        let (engine, generation) = (self.server.engine().cloned()?, self.server.generation());
        Some(Box::new(move || {
            let file = engine.glance(generation, |connection| {
                connection.stored_file(&session, &message, &file, MAX_ATTACHMENT_BYTES)
            });
            file?.ok().flatten()
        }))
    }

    /// Asks the engine where the readers stand, for a page with a file that waits for one or was not read.
    fn ask_about_readers(&mut self, pages: &[&ViewProps]) {
        let Some(engine) = self.server.engine().cloned().filter(|_| self.server.is_reachable()) else { return };
        let folders = pages.iter().filter(|page| page.has_unread_files()).filter_map(|page| page.folder.as_ref());
        let generation = self.server.generation();
        let Some(folder) = self.conversation.readers.next(generation, folders) else { return };
        let asked = folder.clone();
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
        let content = page.and_then(|page| self.content_of(page, &id));
        self.own::<ConversationScope>().look_at(window, Some(LargePicture::of(id.clone())))?;
        let Some(content) = content else { return Ok(()) };
        let decode = move || -> Settle<ConversationScope> {
            let picture = content().and_then(|content| LargePicture::decode(&content, draw_media));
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
