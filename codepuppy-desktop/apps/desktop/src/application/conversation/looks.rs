//! What the page of a chat shows of the files in it besides their names: how large they are, the pictures small and one
//! of them large, and what became of those the assistant was to read. A file is read off the frame, and one that went out
//! is asked of the engine, which has it as it was sent.

use codepuppy_engine::reader_states;
use codepuppy_engine::sidecar_wire::CloudAccessState;
use codepuppy_platform::network::cloud::attachment::{attachment_bytes, attachment_path, attachment_size};
use codepuppy_preview::{FileLook, PictureRoom, ShownFile, ShownFiles, SmallPicture, decode_small};
use codepuppy_session::timeline::ReaderState;
use codepuppy_ui::I18nCatalog;
use feature_conversation::{AttachmentChipView, ChipStatus, FileNote, ViewProps};

use super::*;
use crate::shell::SystemAsk;

/// The rooms a picture is seen in small, over the text and in a message, and the one it is seen in large: at two pixels a
/// point.
const SMALL: [PictureRoom; 2] = [PictureRoom::Covered(112, 112), PictureRoom::Whole(480, 360)];
const LARGE: [PictureRoom; 1] = [PictureRoom::Whole(1196, 2400)];

/// What is in a file, read off the frame.
type Content = Box<dyn FnOnce() -> Option<Vec<u8>> + Send>;

/// What is known of the files the pages show.
#[derive(Default)]
pub(super) struct Looks {
    files: ShownFiles,
    /// The engine that said the rest.
    engine: Option<EngineGeneration>,
    /// Where the connectors stand that read files, by the folder of a chat.
    readers: BTreeMap<CanonicalDirectory, BTreeMap<&'static str, ReaderState>>,
    /// The folders it was asked about since a connector changed.
    asked: BTreeSet<CanonicalDirectory>,
}

impl ConversationScope {
    /// The connectors may not be as they were.
    pub(in crate::application) fn connectors_changed(&mut self) {
        self.looks.asked.clear();
    }
}

impl Looks {
    /// The engine of `generation` runs. What another one said counts no more, and this one may have what that had not.
    fn go_by(&mut self, generation: EngineGeneration) {
        if self.engine.replace(generation) != Some(generation) {
            self.readers.clear();
            self.asked.clear();
            self.files.retry();
        }
    }

    /// The file at `url` was attached again: it may be another one by now.
    pub(super) fn is_attached(&mut self, url: &str) {
        self.files.forget(url);
    }
}

/// The picture a window looks at large.
pub(super) struct LookedAt {
    /// What the page calls its file.
    id: String,
    /// `None` while there are only the pixels of the small one.
    picture: Option<SmallPicture>,
}

impl HostCore {
    /// Puts on `page`, which `state` shows, what is known of its files. `models` are those of its chat.
    pub(super) fn show_files(&self, page: &mut ViewProps, state: &WindowState, models: &ModelsSnapshot) {
        let looks = &self.conversation.looks;
        let timeline = page.session.clone().and_then(|session| self.conversation.snapshot().timeline(&session));
        // One that does not run says nothing.
        let runs = looks.engine == Some(self.server.generation()) && self.engine_reachable();
        let readers = page.folder.as_ref().filter(|_| runs).and_then(|folder| looks.readers.get(folder));
        let known = conversation_binding::KnownFiles { looks: &looks.files, readers };
        conversation_binding::show_files(page, timeline, known);
        if page.attachments.iter().any(|file| file.picture.is_some()) {
            let is_signed_in = || self.cloud.host().access(self.account.epoch()).state != CloudAccessState::LoggedOut;
            page.picture_route = conversation_binding::picture_route(models.image_route(is_signed_in));
        }
        let looked = state.parts.conversation().looks_at.as_ref();
        page.looks_at =
            looked.and_then(|looked| conversation_binding::large_picture(page, &looked.id, looked.picture.as_ref()));
    }

    /// Has what the windows show of files looked up, as far as nobody knows it: one file after the other, and where
    /// their readers stand in one folder.
    pub(in crate::application) fn follow_looks(&mut self) {
        let drawn: Vec<Arc<Presented>> = self.windows.values().filter_map(|state| state.presented.clone()).collect();
        let pages: Vec<&ViewProps> = drawn.iter().filter_map(|drawn| drawn.page.as_ref()?.conversation()).collect();
        let generation = self.server.generation();
        self.conversation.looks.go_by(generation);
        self.look_at_next_file(&pages);
        self.ask_about_readers(&pages);
    }

    fn look_at_next_file(&mut self, pages: &[&ViewProps]) {
        let is_reachable = self.server.engine().is_some() && self.engine_reachable();
        // One that is still looked at may not go along. Of one that arrived the size is known.
        let is_due = |file: &&AttachmentChipView| {
            file.status != ChipStatus::Reading && (!file.url.is_empty() || file.picture.is_some())
        };
        let files = pages.iter().flat_map(|page| page.files().filter(is_due).map(move |file| (*page, file)));
        let shown = files.map(|(page, file)| ShownFile {
            name: file.id(),
            before: &file.url,
            is_in_reach: is_reachable || self.address_of(page, file).is_some(),
        });
        let shown: Vec<ShownFile<'_>> = shown.collect();
        let Some(name) = self.conversation.looks.files.follow(&shown) else { return };
        let found = pages.iter().find_map(|page| Some((*page, page.files().find(|file| file.id() == name)?)));
        let look: Option<Box<dyn FnOnce() -> Option<FileLook> + Send>> = found.and_then(|(page, file)| {
            if file.picture.is_none() {
                let url = file.url.clone();
                return Some(Box::new(move || Some(FileLook { bytes: attachment_size(&url), picture: None })) as _);
            }
            let content = self.content_of(page, file)?;
            Some(Box::new(move || Some(FileLook::of_picture(&content()?, &SMALL))) as _)
        });
        let (read, unread) = (name.clone(), name.clone());
        let submitted = look.is_some_and(|look| {
            let work = move || -> Settle<ConversationScope> {
                let look = look().unwrap_or_default();
                Box::new(move |own, _, _| {
                    own.looks.files.is_read(read, look);
                    None
                })
            };
            let work = Job::on(LaneName::Files, work).within(&[]).lost_untold();
            self.submit(work.if_lost(move |own, _, _| own.looks.files.forget(&unread))).is_ok()
        });
        if !submitted {
            // The next frame tries again.
            self.conversation.looks.files.forget(&name);
        }
    }

    /// The address that has what is in `file` of `page`, or where it is on this computer. `None` for one that went out:
    /// what is at its address now need not be what was sent.
    fn address_of<'a>(&'a self, page: &'a ViewProps, file: &'a AttachmentChipView) -> Option<&'a str> {
        if !file.url.is_empty() {
            return Some(&file.url);
        }
        let part = file.part.as_ref()?;
        let row = page.timeline.iter().find(|row| row.part == *part)?;
        let sent = self.conversation.snapshot().timeline(page.session.as_ref()?)?.attached(&row.message, part)?;
        Some(sent.url.as_str()).filter(|url| url.starts_with("data:"))
    }

    /// What reads `file` of `page`; `None` when nobody can now.
    fn content_of(&self, page: &ViewProps, file: &AttachmentChipView) -> Option<Content> {
        if let Some(url) = self.address_of(page, file).map(str::to_owned) {
            return Some(Box::new(move || attachment_bytes(&url, MAX_ATTACHMENT_BYTES)));
        }
        let (session, part) = (page.session.clone()?, file.part.clone()?);
        let message = page.timeline.iter().find(|row| row.part == part)?.message.clone();
        let (engine, generation) = (self.server.engine().cloned()?, self.server.generation());
        Some(Box::new(move || {
            let sent = engine
                .glance(generation, |connection| connection.sent_file(&session, &message, &part, MAX_ATTACHMENT_BYTES));
            sent?.ok().flatten()
        }))
    }

    /// Asks the engine where the readers stand, for a page with a file that waits for one or was not read.
    fn ask_about_readers(&mut self, pages: &[&ViewProps]) {
        let Some(engine) = self.server.engine().cloned().filter(|_| self.engine_reachable()) else { return };
        let is_unread = |file: &AttachmentChipView| matches!(file.note, Some(FileNote { tone, .. }) if tone != Some(codepuppy_ui::Tone::Success));
        let folders = pages.iter().filter(|page| page.files().any(is_unread)).filter_map(|page| page.folder.clone());
        let Some(folder) = folders.into_iter().find(|folder| !self.conversation.looks.asked.contains(folder)) else {
            return;
        };
        let (generation, asked) = (self.server.generation(), folder.clone());
        let ask = move || -> Settle<ConversationScope> {
            let listed = engine.glance(generation, |connection| connection.connectors(&folder).ok()).flatten();
            Box::new(move |own, standing, _| {
                // Without an answer they stand where they stood.
                if let Some(listed) = listed.filter(|_| standing.is_current()) {
                    own.looks.readers.insert(folder, reader_states(&listed));
                }
                None
            })
        };
        if self.submit(Job::on(LaneName::Engine, ask).lost_untold()).is_ok() {
            self.conversation.looks.asked.insert(asked);
        }
    }

    /// Shows the picture the page of `window` calls `id` large, at first with the pixels of the small one.
    pub(super) fn open_picture(&mut self, window: WindowId, id: String) -> Result<(), HostError> {
        let drawn = self.windows.get(&window).ok_or(HostError::UnknownWindow)?.presented.clone();
        let page = drawn.as_ref().and_then(|drawn| drawn.page.as_ref()?.conversation());
        let file = page.and_then(|page| Some((page, page.files().find(|file| file.id() == id)?)));
        let content = file.and_then(|(page, file)| self.content_of(page, file));
        let looked = LookedAt { id: id.clone(), picture: None };
        self.look_at(window, Some(looked))?;
        let Some(content) = content else { return Ok(()) };
        let decode = move || -> Settle<ConversationScope> {
            let picture = content().and_then(|content| decode_small(&content, &LARGE));
            Box::new(move |own, _, _| {
                let looked = own.window(window).and_then(|part| part.looks_at.as_mut());
                if let Some(looked) = looked.filter(|looked| looked.id == id) {
                    looked.picture = picture;
                }
                None
            })
        };
        // The small one is there where no lane has room for it.
        self.submit(Job::on(LaneName::Files, decode).within(&[]).lost_untold()).ok();
        Ok(())
    }

    pub(super) fn look_at(&mut self, window: WindowId, looked: Option<LookedAt>) -> Result<(), HostError> {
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
