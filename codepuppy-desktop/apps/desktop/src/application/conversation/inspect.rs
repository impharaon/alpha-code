//! A chat looked at as a whole: how full the context of its model is, its figures, and the file a user takes
//! it along in. What it comes to `codepuppy_session::record` decides.

use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_engine::EngineReadError;
use codepuppy_platform::system::files::{CopyPlace, save_bytes_with};
use codepuppy_session::record::{ChatFigures, ContextUsage, RecordFormat};
use codepuppy_ui::I18nCatalog;
use codepuppy_ui::system::local_time;
use feature_conversation::ChatInfoView;

use super::*;

/// What the host knows of how full the chats are, each as the engine said last.
#[derive(Default)]
pub(super) struct ChatUsages {
    known: BTreeMap<SessionId, ContextUsage>,
    /// Chats the engine is asked about, and whether more happened in one since.
    reading: BTreeMap<SessionId, bool>,
}

impl ChatUsages {
    /// The chats are gone. Returns how full they were.
    pub(super) fn forget(&mut self) -> Self {
        Self { known: std::mem::take(&mut self.known), reading: BTreeMap::new() }
    }

    /// The chats are there after all, as full as the engine said since or else as they were in `left`.
    pub(super) fn take_back(&mut self, left: Self) {
        for (session, usage) in left.known {
            self.known.entry(session).or_insert(usage);
        }
    }
}

/// What a rule of this application is called, of which the engine knows only the `file`.
fn own_rule(file: &str) -> Option<Message> {
    let of = |key, name| {
        let kept = Path::new(codepuppy_storage::relative_path(key)).file_name();
        kept.is_some_and(|kept| kept == file).then_some(name)
    };
    of(LayoutKey::Identity, Message::ContextRuleIdentity)
        .or_else(|| of(LayoutKey::Behavior, Message::ContextRuleBehavior))
}

/// The figures of a chat, with when it began and when something was last said in it as the clock of the user
/// showed it.
struct Figures {
    of: ChatFigures,
    started: String,
    updated: String,
}

/// The figures of a chat as a window shows them.
pub(super) struct ChatInfo {
    session: SessionId,
    /// `None` while they are read; the reason when they cannot be.
    figures: Option<Result<Figures, Message>>,
    /// A file of it is on its way to where the user wants it.
    is_exporting: bool,
    /// Where the last one is now.
    exported_to: Option<PathBuf>,
}

impl ChatInfo {
    /// The figures as a window shows them that was without them for a while, if they were read. What was on its
    /// way meanwhile did not find them.
    pub(super) fn again(self) -> Option<Self> {
        self.figures.is_some().then_some(Self { is_exporting: false, ..self })
    }
}

/// A chat that is written out as soon as the user said where to.
pub(crate) struct Export {
    session: SessionId,
    pub(crate) directory: PathBuf,
    pub(crate) name: String,
    content: String,
}

impl Own<'_, ConversationScope> {
    /// The figures `window` shows of `session`, unless it has turned to something else.
    fn info_of(&mut self, window: WindowId, session: &SessionId) -> Option<&mut ChatInfo> {
        self.window(window)?.info.as_mut().filter(|info| info.session == *session)
    }
}

impl HostCore {
    /// The chat `window` shows and the folder it works in.
    fn chat_shown(&self, window: WindowId) -> Option<(SessionId, CanonicalDirectory)> {
        let chat = self.windows.get(&window)?.chat.as_ref()?;
        Some((chat.session.clone()?, chat.directory.clone()))
    }

    /// Something happened in `session`: how full it is now is asked for when a window shows it.
    pub(super) fn usage_due(&mut self, session: &SessionId) {
        let of = |window| self.chat_shown(window).filter(|(shown, _)| shown == session);
        let Some((session, directory)) = self.windows.ids().into_iter().find_map(of) else { return };
        let Some(engine) = self.server.engine().cloned().filter(|_| self.engine_reachable()) else { return };
        let generation = self.server.generation();
        if let Some(more) = self.conversation.usages.reading.get_mut(&session) {
            *more = true;
            return;
        }
        let (settings, memory) = (self.settings.shared_snapshot(), self.settings.memory());
        let open = self.workspace.snapshot().open;
        let project = open.into_iter().find(|open| open.directory == directory).map(|open| open.project);
        let asked = session.clone();
        let read = move || -> Settle<ConversationScope> {
            let reading = engine.glance(generation, |connection| connection.context_of(&asked, &directory).ok());
            let usage = reading.flatten().map(|reading| {
                let remembered = memory.injection(project.as_ref(), &ui_value(&settings).memory);
                ContextUsage::of(reading, &remembered.render())
            });
            Box::new(move |own, standing, effects| {
                let again = own.usages.reading.remove(&asked).unwrap_or_default();
                // Without an answer it is as full as it was.
                if let Some(usage) = usage.filter(|_| standing.is_current()) {
                    own.usages.known.insert(asked.clone(), usage);
                }
                if again {
                    effects.raise(ConversationEffect::UsageDue(asked));
                }
                None
            })
        };
        let lost = session.clone();
        let read = Job::on(LaneName::Engine, read).within(&[Scope::Account]).lost_untold();
        let read = read.if_lost(move |own, _, _| {
            own.usages.reading.remove(&lost);
        });
        // A lane that is full says it after the next answer.
        if self.submit(read).is_ok() {
            self.conversation.usages.reading.insert(session, false);
        }
    }

    /// Shows what the context of the chat in `window` is filled with, or closes that.
    pub(super) fn turn_context(&mut self, window: WindowId) {
        let Some((session, _)) = self.chat_shown(window) else { return };
        let mut own = self.own::<ConversationScope>();
        let Some(part) = own.window(window) else { return };
        part.context_of = if part.context_of.as_ref() == Some(&session) { None } else { Some(session.clone()) };
        let opened = part.context_of.is_some();
        self.windows.redraw(window);
        if opened {
            self.usage_due(&session);
        }
    }

    /// Has the engine sum up the chat of `window` to make room, in the tier currently shown to the user.
    pub(super) fn compact_chat(&mut self, window: WindowId) -> Result<(), HostError> {
        let Some(key) = self.draft_key(window) else { return Ok(()) };
        let Some((_, directory)) = self.chat_shown(window) else { return Ok(()) };
        let Some(control) = self.conversation.session.compact_chat(&key, directory) else { return Ok(()) };
        self.send_control(Some(window), control)?;
        if let Some(part) = self.own::<ConversationScope>().window(window) {
            part.context_of = None;
        }
        Ok(())
    }

    /// Shows the figures of the chat in `window`, or closes them.
    pub(super) fn turn_info(&mut self, window: WindowId) -> Result<(), HostError> {
        let Some((session, _)) = self.chat_shown(window) else { return Ok(()) };
        self.windows.redraw(window);
        let mut own = self.own::<ConversationScope>();
        let Some(part) = own.window(window) else { return Err(HostError::UnknownWindow) };
        if part.info.take().is_some_and(|info| info.session == session) {
            return Ok(());
        }
        let info = ChatInfo { session: session.clone(), figures: None, is_exporting: false, exported_to: None };
        part.info = Some(info);
        self.read_record(window, session, None)
    }

    /// Has the chat of `window` written into a file of `format` where the user wants it.
    pub(super) fn export_chat(&mut self, window: WindowId, format: RecordFormat) -> Result<(), HostError> {
        let Some((session, directory)) = self.chat_shown(window) else { return Ok(()) };
        let mut own = self.own::<ConversationScope>();
        let Some(info) = own.info_of(window, &session).filter(|info| !info.is_exporting) else { return Ok(()) };
        (info.is_exporting, info.exported_to) = (true, None);
        self.windows.redraw(window);
        self.read_record(window, session, Some((format, directory)))
    }

    /// Reads all of `session` for `window`: its figures, and what a file of it says when one is wanted.
    fn read_record(
        &mut self,
        window: WindowId,
        session: SessionId,
        file: Option<(RecordFormat, CanonicalDirectory)>,
    ) -> Result<(), HostError> {
        let is_for_file = file.is_some();
        let (asked, unread) = (session.clone(), session.clone());
        let failed = move |own: &mut Own<'_, ConversationScope>, why: Message| {
            let info = own.info_of(window, &unread)?;
            if !is_for_file {
                info.figures = Some(Err(why));
                return None;
            }
            info.is_exporting = false;
            Some(HostError::OperationRefused(Message::ChatExportFailed))
        };
        let Some(engine) = self.server.engine().cloned() else {
            let told = failed(&mut self.own::<ConversationScope>(), Message::ChatInfoUnread);
            return told.map_or(Ok(()), Err);
        };
        let (lost, unasked) = (failed.clone(), failed.clone());
        let read = move || -> Settle<ConversationScope> {
            let demand = EngineDemand::user("conversation.info");
            let read = engine.on_connection(demand, |connection| connection.chat_record(&asked));
            // All of it is put together here, off the frame: a long chat is a long text.
            let read = read.unwrap_or(Err(EngineReadError::Malformed)).map(|(record, document)| {
                let export = file.map(|(format, directory)| Export {
                    session: asked.clone(),
                    directory: PathBuf::from(directory.as_str()),
                    name: record.file_name(format),
                    content: match format {
                        RecordFormat::Markdown => record.markdown(),
                        RecordFormat::Json => document,
                    },
                });
                let of = record.figures();
                (Figures { started: local_time(of.started_at), updated: local_time(of.updated_at), of }, export)
            });
            Box::new(move |own, _, _| {
                let (figures, export) = match read {
                    Ok(read) => read,
                    Err(EngineReadError::SessionNotFound) => return failed(own, Message::ChatInfoGone),
                    Err(_) => return failed(own, Message::ChatInfoUnread),
                };
                own.info_of(window, &asked)?.figures = Some(Ok(figures));
                if export.is_some() {
                    own.window(window)?.exports = export;
                }
                None
            })
        };
        let read = Job::on(LaneName::Engine, read).asked_in(window).within(&[Scope::Account]);
        let read = read.if_lost(move |own, _, _| drop(lost(own, Message::ChatInfoUnread)));
        self.submit(read).map_err(|busy| {
            unasked(&mut self.own::<ConversationScope>(), Message::ChatInfoUnread);
            busy.into()
        })
    }

    /// The chat `window` wants to know a place for, once for every press.
    pub(in crate::application) fn take_export(&mut self, window: WindowId) -> Option<Export> {
        self.own::<ConversationScope>().window(window)?.exports.take()
    }

    /// The user said where `export` of `window` goes, or closed the dialog without a place.
    pub(in crate::application) fn export_placed(
        &mut self,
        window: WindowId,
        export: Export,
        place: Result<Option<PathBuf>, SystemFailure>,
    ) -> Result<(), HostError> {
        let Export { session, content, .. } = export;
        self.windows.redraw(window);
        let ended = move |own: &mut Own<'_, ConversationScope>, exported_to: Option<PathBuf>| {
            if let Some(info) = own.info_of(window, &session) {
                (info.is_exporting, info.exported_to) = (false, exported_to);
            }
        };
        let to = match place {
            Ok(Some(path)) => CopyPlace::chosen_now(path),
            unplaced => {
                ended(&mut self.own::<ConversationScope>(), None);
                let refused = HostError::OperationRefused(Message::ChatExportFailed);
                return unplaced.map(drop).map_err(|_| refused);
            }
        };
        let (lost, unasked) = (ended.clone(), ended.clone());
        let store = self.cloud.file_store();
        let write = move || -> Settle<ConversationScope> {
            let written = save_bytes_with(content.as_bytes(), &to, Some(store.as_ref()));
            Box::new(move |own, _, _| {
                ended(own, written.is_ok().then(|| to.path().to_owned()));
                let why = |failure| match failure {
                    SystemFailure::Taken => Message::WorkspaceFileCopyTaken,
                    _ => Message::ChatExportFailed,
                };
                written.err().map(|failure| HostError::OperationRefused(why(failure)))
            })
        };
        // The text was read, and the user said where it goes.
        let write = Job::on(LaneName::Files, write).asked_in(window).within(&[]);
        self.submit(write.if_lost(move |own, _, _| lost(own, None))).map_err(|busy| {
            unasked(&mut self.own::<ConversationScope>(), None);
            busy.into()
        })
    }

    /// What `window` shows of its chat as a whole.
    pub(super) fn show_record(&self, window: WindowId, props: &mut feature_conversation::ViewProps) {
        let Some((session, _)) = self.chat_shown(window) else { return };
        let Some(state) = self.windows.get(&window) else { return };
        let (part, catalog) = (state.parts.conversation(), I18nCatalog::new(state.summary.locale));
        let is_open = part.context_of.as_ref() == Some(&session);
        let usage = self.conversation.usages.known.get(&session);
        props.context = usage.map(|usage| conversation_binding::context_view(usage, is_open, own_rule, &catalog));
        let info = part.info.as_ref().filter(|info| info.session == session);
        props.info = info.map(|info| ChatInfoView {
            figures: info.figures.as_ref().map(|read| {
                let Figures { of, started, updated } = read.as_ref().map_err(|why| *why)?;
                Ok(conversation_binding::figures_view(of, started, updated, &catalog))
            }),
            exporting: info.is_exporting,
            exported: info.exported_to.as_ref().map(|path| catalog.exported_to(&path.to_string_lossy())),
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::storage::Confidentiality;
    use codepuppy_platform::own_files;

    use super::*;
    use crate::composition::PlatformWriteHardening;

    /// The user named the file, and what goes into it was read before that.
    #[test]
    fn a_chat_is_written_where_the_user_wants_it_whatever_becomes_of_the_account() {
        let nonce = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        let root = own_files::real(&std::env::temp_dir()).unwrap().join(format!("cp-export-{}", nonce.as_str()));
        own_files::make_folder(&root).unwrap();
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.join("data")).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, None).unwrap();
        let window = host.open_window(Surface::Conversation).window();
        let release = host.core.borrow_mut().hold_lane(LaneName::Files);
        let (directory, name) = (root.clone(), String::from("chat.md"));
        let content = String::from("# A chat\n");
        let export = Export { session: SessionId::new("ses_1").unwrap(), directory, name, content };
        host.export_placed(window, export, Ok(Some(root.join("chat.md"))));
        host.account_service().unwrap().forget_all_credentials();
        host.account_changed();
        drop(release);
        host.flush_background();
        let written = own_files::read(&root.join("chat.md")).ok();
        own_files::remove_folder(&root).unwrap();
        assert_eq!((written.as_deref(), host.job_error(window)), (Some("# A chat\n".as_bytes()), None));
    }

    /// The dialog asked about the file that was there. Another one that came into its place since is left alone.
    #[test]
    fn a_chat_replaces_only_the_file_the_user_was_asked_about() {
        let nonce = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        let root = own_files::real(&std::env::temp_dir()).unwrap().join(format!("cp-export-{}", nonce.as_str()));
        own_files::make_folder(&root).unwrap();
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.join("data")).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composition, None).unwrap();
        let window = host.open_window(Surface::Conversation).window();
        let place = root.join("chat.md");
        let puts = |text: &[u8]| {
            codepuppy_storage::write_durable(&place, text, Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        };
        let exports = |meanwhile: Option<&[u8]>| {
            let release = host.core.borrow_mut().hold_lane(LaneName::Files);
            let (directory, name) = (root.clone(), String::from("chat.md"));
            let content = String::from("# A chat\n");
            let export = Export { session: SessionId::new("ses_1").unwrap(), directory, name, content };
            host.export_placed(window, export, Ok(Some(place.clone())));
            meanwhile.into_iter().for_each(puts);
            drop(release);
            host.flush_background();
            (own_files::read(&place).unwrap(), host.job_error(window))
        };
        puts(b"what the dialog asked about");
        let swapped = exports(Some(b"theirs"));
        let asked_again = exports(None);
        own_files::remove_folder(&root).unwrap();
        let taken = HostError::OperationRefused(Message::WorkspaceFileCopyTaken);
        assert_eq!(swapped, (b"theirs".to_vec(), Some(taken)));
        assert_eq!(asked_again, (b"# A chat\n".to_vec(), None));
    }
}
