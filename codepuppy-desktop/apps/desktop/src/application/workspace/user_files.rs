//! What the user does with folders and files outside the page: goes on in a folder they worked in before,
//! chooses one in the dialog of the system, hands a file to another application, keeps a copy of it, and
//! follows a link of an answer. The dialogs belong to the window; whatever looks at the disk or waits for
//! the system runs on the folder lane.

use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::system::files::{CopyPlace, Handed, SystemFilesPort, make_folder, save_bytes_with};
use codepuppy_preview::opens_in_editor;
use codepuppy_workspace::{LinkTarget, link_target};
use feature_workspace::FolderChoiceView;

use super::*;
use crate::application::use_cases::HostEffect;
use crate::shell::SystemAsk;

/// What the user has outside the data root.
#[derive(Clone, Default)]
pub struct UserFiles {
    /// What opens and shows their files; without it nothing here can.
    pub system: Option<Arc<dyn SystemFilesPort>>,
    /// The folder they work in while they have no project. It is made when they first use it.
    pub default_folder: Option<PathBuf>,
}

/// What the workspaces know of the user's folders.
pub(super) struct UserFolders {
    files: UserFiles,
    /// The default folder as the workspaces name it.
    default_folder: Option<CanonicalDirectory>,
    /// Those of earlier runs and of this one, the last one first; `None` until they are asked for.
    recent: Option<Vec<CanonicalDirectory>>,
}

/// What another program does with a file.
#[derive(Clone, Debug, PartialEq, Eq)]
enum HandOn {
    Open { editor: Option<String> },
    Look,
    Reveal,
    CopyTo(CopyPlace),
}

impl HandOn {
    fn run(&self, system: &dyn SystemFilesPort, file: Handed<'_>) -> Result<(), SystemFailure> {
        match self {
            // An editor that is not there any more leaves the file to what the system has for it.
            Self::Open { editor: Some(editor) } => system.open(file, Some(editor)).or_else(|_| system.open(file, None)),
            Self::Open { editor: None } => system.open(file, None),
            Self::Look => system.look(file),
            Self::Reveal => system.reveal(file),
            Self::CopyTo(place) => system.save_copy(file, place),
        }
    }

    /// Why it was not done, with what helps.
    const fn refusal(&self, failure: SystemFailure) -> codepuppy_ui::Message {
        use codepuppy_ui::Message;
        match (self, failure) {
            (Self::Open { .. }, SystemFailure::Unsupported) => Message::WorkspaceFileNoApplication,
            (Self::CopyTo(_), SystemFailure::NotPermitted | SystemFailure::Gone | SystemFailure::Device) => {
                Message::WorkspaceFileCopyRefused
            }
            (Self::CopyTo(_), SystemFailure::Taken) => Message::WorkspaceFileCopyTaken,
            (Self::CopyTo(_), _) => Message::WorkspaceFileCopyFailed,
            (Self::Open { .. } | Self::Look | Self::Reveal, SystemFailure::NotPermitted) => {
                Message::WorkspaceFileNoPermission
            }
            (Self::Open { .. } | Self::Look | Self::Reveal, SystemFailure::Gone) => Message::WorkspaceFileGone,
            (Self::Open { .. } | Self::Look | Self::Reveal, _) => Message::WorkspaceFileOpenFailed,
        }
    }
}

const NOT_CREATED: HostError = HostError::OperationRefused(codepuppy_ui::Message::WorkspaceDefaultFolderFailed);

impl UserFolders {
    pub(super) fn new(files: UserFiles) -> Self {
        let named = files.default_folder.as_deref().and_then(Path::to_str);
        let default_folder = named.and_then(|path| CanonicalDirectory::new(path).ok());
        Self { files, default_folder, recent: None }
    }

    /// What opens and shows their files.
    pub(super) fn system(&self) -> Option<Arc<dyn SystemFilesPort>> {
        self.files.system.clone()
    }

    /// The folder of whoever is in no project.
    pub(super) const fn default_folder(&self) -> Option<&CanonicalDirectory> {
        self.default_folder.as_ref()
    }

    /// The folders of the last look at what is stored.
    pub(super) fn know(&mut self, recent: Vec<CanonicalDirectory>) {
        self.recent = Some(recent);
    }

    /// Nothing is stored of them any more.
    pub(super) fn forget(&mut self) {
        self.recent = Some(Vec::new());
    }

    /// Whatever is stored of them is still there: it is asked for once more.
    pub(super) fn unread(&mut self) {
        self.recent = None;
    }

    /// What makes the default folder when the path it gets leads to that one. Any other folder is nobody's to make.
    pub(super) fn maker(&self) -> impl FnOnce(&str) -> Result<(), HostError> + use<> {
        let default = self.default_folder.clone();
        move |path| {
            let place = real_place(path);
            let default = default.filter(|default| place.is_some() && real_place(default.as_str()) == place);
            default.map_or(Ok(()), |default| make_folder(Path::new(default.as_str())).map_err(|_| NOT_CREATED))
        }
    }

    /// The folders a window can go on in, as the page names them. The default one is there from the start.
    pub(super) fn choices(&self, locale: Locale) -> Vec<FolderChoiceView> {
        let catalog = codepuppy_ui::I18nCatalog::new(locale);
        let recent = self.recent.as_deref().unwrap_or_default();
        let unused = self.default_folder.as_ref().filter(|default| !recent.contains(default));
        let folders: Vec<&CanonicalDirectory> = unused.into_iter().chain(recent).collect();
        let name = |folder: &CanonicalDirectory| {
            let path = folder.as_str();
            path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
        };
        let label = |folder: &CanonicalDirectory| {
            if Some(folder) == self.default_folder.as_ref() {
                return format!("Code Puppy · {}", catalog.text(codepuppy_ui::Message::WorkspaceDefaultFolder));
            }
            let own = name(folder);
            // Two of one name are told apart by their place.
            let is_shared = folders.iter().filter(|other| name(other) == own).count() > 1;
            if is_shared { format!("{own} · {}", folder.as_str()) } else { own }
        };
        folders.iter().map(|folder| FolderChoiceView { directory: (*folder).clone(), label: label(folder) }).collect()
    }
}

impl HostCore {
    /// Reads which folders the user worked in, once a window shows the page that lists them.
    pub(in crate::application) fn read_recent_folders(&mut self) {
        let lists_them = |state: &WindowState| state.shows(Surface::Workspace);
        if self.workspace.folders.recent.is_some() || !self.windows.values().any(lists_them) {
            return;
        }
        let (store, default) = (self.workspace.app_state.clone(), self.workspace.folders.default_folder.clone());
        let read = move || -> Settle<WorkspaceScope> {
            let recent = store.read().map(|document| document.state().recent_workspaces).unwrap_or_default();
            let real = default.and_then(|default| real_place(default.as_str()));
            Box::new(move |own, _, _| {
                own.folders.know(recent);
                own.folders.default_folder = real.or(own.folders.default_folder.take());
                None
            })
        };
        if self.submit(folder_job(read)).is_ok() {
            // Asked for once. The lane keeps the order, so what is stored after this is known after it too.
            self.workspace.folders.know(Vec::new());
        }
    }

    /// Lets the user choose a folder in the dialog of the system, which begins in the default one. It opens
    /// all the same when that cannot be made.
    pub(super) fn ask_for_folder(&mut self, window: WindowId) {
        let start = self.workspace.folders.default_folder.as_ref().map(|folder| PathBuf::from(folder.as_str()));
        let prepare = move || -> Settle<WorkspaceScope> {
            let start = start.filter(|start| make_folder(start).is_ok());
            Box::new(move |_, _, effects| {
                effects.raise(HostEffect::AskSystem { window, ask: SystemAsk::ChooseFolder { start } });
                None
            })
        };
        let prepare = folder_job(prepare).asked_in(window).lost_untold().if_lost(move |_, _, effects| {
            effects.look_again(HostEffect::AskSystem { window, ask: SystemAsk::ChooseFolder { start: None } });
        });
        if self.submit(prepare).is_err() {
            self.windows.ask_system(window, SystemAsk::ChooseFolder { start: None });
        }
    }

    /// Has another program take the file at `path` of the folder `window` is in.
    fn hand_on(&mut self, file: DraftKey, window: WindowId, to: HandOn) -> Result<(), HostError> {
        let disk = self.workspace.disk.clone();
        let system = self.workspace.folders.files.system.clone();
        let hand = move || -> Settle<WorkspaceScope> {
            // The page says what is wrong with a file that is not there; whether another program may have it
            // is asked where it is handed over, and editor choice follows the real resolved target name.
            let done = disk.real(&file).map_err(|error| DomainError::File(error).into()).and_then(|real| {
                let to = match to {
                    HandOn::Open { editor: Some(editor) } => {
                        let target_name = real.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
                        HandOn::Open { editor: opens_in_editor(&target_name).then_some(editor) }
                    }
                    other => other,
                };
                let of = Handed::OfWorkspace { workspace: Path::new(file.directory.as_str()), file: &file.path };
                let done = system.map_or(Err(SystemFailure::Unsupported), |system| to.run(system.as_ref(), of));
                done.map_err(|failure| HostError::OperationRefused(to.refusal(failure)))
            });
            Box::new(move |_, _, _| done.err())
        };
        Ok(self.submit(folder_job(hand).asked_in(window))?)
    }

    fn file_in(&self, window: WindowId, path: String) -> Result<DraftKey, HostError> {
        Ok(DraftKey { directory: self.chat_of(window)?.directory, path })
    }

    /// Opens the file at `path` with the user's editor when it is text, and with what the system has for it
    /// otherwise.
    pub(super) fn open_with(&mut self, window: WindowId, path: String) -> Result<(), HostError> {
        let DraftKey { directory, path } = self.file_in(window, path)?;
        self.open_file_of(window, directory, path)
    }

    /// The same for the file at `path` of `directory`, whichever folder `window` is in.
    pub(in crate::application) fn open_file_of(
        &mut self,
        window: WindowId,
        directory: CanonicalDirectory,
        path: String,
    ) -> Result<(), HostError> {
        let editor = ui_value(&self.settings.shared_snapshot()).general.open_files_with;
        let editor = Some(editor).filter(|editor| !editor.is_empty());
        self.hand_on(DraftKey { directory, path }, window, HandOn::Open { editor })
    }

    /// Opens a text file of the application itself with the user's editor, or with what the system has for it.
    /// Where nothing opens it the user sees it in its folder.
    pub(in crate::application) fn open_own_file(&mut self, window: WindowId, path: PathBuf) -> Result<(), HostError> {
        let editor = ui_value(&self.settings.shared_snapshot()).general.open_files_with;
        let open = HandOn::Open { editor: Some(editor).filter(|editor| !editor.is_empty()) };
        let system = self.workspace.folders.files.system.clone();
        let hand = move || -> Settle<WorkspaceScope> {
            let done = system.map_or(Err(SystemFailure::Unsupported), |system| {
                let file = Handed::Own(&path);
                match open.run(system.as_ref(), file) {
                    Err(SystemFailure::Unsupported) => system.reveal(file),
                    done => done,
                }
            });
            let done = done.map_err(|failure| HostError::OperationRefused(open.refusal(failure)));
            Box::new(move |_, _, _| done.err())
        };
        Ok(self.submit(folder_job(hand).asked_in(window))?)
    }

    /// Shows the folder that `make` names, which has files of the user in it that the application writes.
    pub(in crate::application) fn open_own_folder(
        &mut self,
        window: WindowId,
        make: impl FnOnce() -> Result<PathBuf, HostError> + Send + 'static,
    ) -> Result<(), HostError> {
        let system = self.workspace.folders.files.system.clone();
        let hand = move || -> Settle<WorkspaceScope> {
            let open = HandOn::Open { editor: None };
            let done = make().and_then(|folder| {
                let done = system
                    .map_or(Err(SystemFailure::Unsupported), |system| open.run(system.as_ref(), Handed::Own(&folder)));
                done.map_err(|failure| HostError::OperationRefused(open.refusal(failure)))
            });
            Box::new(move |_, _, _| done.err())
        };
        Ok(self.submit(folder_job(hand).asked_in(window))?)
    }

    pub(super) fn look_at_file(&mut self, window: WindowId, path: String) -> Result<(), HostError> {
        self.hand_on(self.file_in(window, path)?, window, HandOn::Look)
    }

    pub(super) fn reveal_file(&mut self, window: WindowId, path: String) -> Result<(), HostError> {
        self.hand_on(self.file_in(window, path)?, window, HandOn::Reveal)
    }

    /// Asks where a copy of the file at `path` goes, when there is one to copy: the file, or what `window`
    /// typed in it and did not save.
    pub(in crate::application) fn save_copy(&mut self, window: WindowId, path: String) -> Result<(), HostError> {
        let (file, disk) = (self.file_in(window, path)?, self.workspace.disk.clone());
        let is_typed = self.workspace.service.with_work(window, |work| work.is_changed(&file));
        let look = move || -> Settle<WorkspaceScope> {
            let found = if is_typed { Ok(()) } else { disk.real(&file).map(drop) };
            Box::new(move |_, _, effects| match found {
                Ok(()) => {
                    let name = file.path.rsplit('/').next().unwrap_or(&file.path).to_owned();
                    effects.raise(HostEffect::AskSystem { window, ask: SystemAsk::SaveCopy { file, name } });
                    None
                }
                Err(error) => Some(DomainError::File(error).into()),
            })
        };
        Ok(self.submit(folder_job(look).asked_in(window))?)
    }

    /// Puts a copy of `file` where the user wants it, with what `window` shows of it.
    fn copy_to(&mut self, window: WindowId, file: DraftKey, place: CopyPlace) -> Result<(), HostError> {
        let Some(text) = self.workspace.service.with_work(window, |work| work.unsaved(&file)) else {
            return self.hand_on(file, window, HandOn::CopyTo(place));
        };
        let store = Arc::clone(&self.workspace.disk.store);
        let write = move || -> Settle<WorkspaceScope> {
            let written = save_bytes_with(&text, &place, Some(store.as_ref())).err();
            let refusal = written.map(|failure| HostError::OperationRefused(HandOn::CopyTo(place).refusal(failure)));
            Box::new(move |_, _, _| refusal)
        };
        Ok(self.submit(folder_job(write).asked_in(window))?)
    }

    /// Opens what the link in a chat of `window` names: the browser, the preview or nothing.
    pub(in crate::application) fn follow_link(&mut self, window: WindowId, link: &str) -> Result<(), HostError> {
        self.follow_link_from(window, link, "")
    }

    /// [`Self::follow_link`] in what the preview of `window` shows: a file, or the report of a run, which names
    /// files of the project the run worked in.
    pub(super) fn follow_link_of_file(&mut self, window: WindowId, link: &str) -> Result<(), HostError> {
        let shown = self.shown_resource(window);
        let run = shown.as_ref().and_then(|shown| self.automations().service()?.run_of_report(shown));
        if let Some(project) = run.map(|run| run.project.clone()) {
            let Some(path) = self.go_to(window, link_target(link, project.as_ref(), ""))? else { return Ok(()) };
            self.show_file_of(window, project.ok_or(HostError::NoWorkspace)?, path);
            return Ok(());
        }
        let folder = match &shown {
            Some(PreviewResourceRef::WorkspaceFile { relative_path, .. }) => relative_path.rsplit_once('/'),
            _ => None,
        };
        self.follow_link_from(window, link, folder.map_or("", |(folder, _)| folder))
    }

    /// Opens what a link names that is relative to `folder` of the open one.
    fn follow_link_from(&mut self, window: WindowId, link: &str, folder: &str) -> Result<(), HostError> {
        let chat = self.windows.get(&window).ok_or(HostError::UnknownWindow)?.chat.clone();
        let target = link_target(link, chat.as_ref().map(|chat| &chat.directory), folder);
        let Some(path) = self.go_to(window, target)? else { return Ok(()) };
        let workspace = chat.ok_or(HostError::NoWorkspace)?.workspace;
        self.switch_surface(window, Surface::Workspace);
        self.show_file(window, workspace, path)
    }

    /// Goes where a link leads. Returns the path of a file, which is left to the caller to show.
    fn go_to(&mut self, window: WindowId, target: LinkTarget) -> Result<Option<String>, HostError> {
        match target {
            LinkTarget::Address(address) => self.windows.ask_system(window, SystemAsk::OpenLink(address)),
            LinkTarget::Place => {}
            LinkTarget::File(path) => return Ok(Some(path)),
            LinkTarget::Outside => {
                return Err(HostError::OperationRefused(codepuppy_ui::Message::WorkspaceLinkOutside));
            }
        }
        Ok(None)
    }

    /// Shows the file at `path` of `folder` in `window`, which goes to work there. When that folder is gone the
    /// window says so and stays where it is.
    pub(in crate::application) fn show_file_of(&mut self, window: WindowId, folder: CanonicalDirectory, path: String) {
        if let Some(state) = self.windows.get_mut(&window) {
            state.opening.push_back(Opening::File { folder, path });
        }
        self.open_waiting(window);
    }

    /// The folder of the file at `path` that `window` opens was looked up.
    pub(super) fn file_folder_found(&mut self, window: WindowId, path: String, found: FolderFound) {
        let shown = found.and_then(|(workspace, directory)| {
            // It keeps the chat it is in there.
            if self.chat_folder(window) != Some(&directory) {
                self.leave_started_chat(window, workspace.clone());
                self.enter_chat(window, workspace.clone(), directory, None);
            }
            self.switch_surface(window, Surface::Workspace);
            self.show_file(window, workspace, path)
        });
        if let Err(error) = shown {
            self.windows.tell(window, error);
        }
    }
}

/// Where the workspaces find the folder at `path`, which may still have to be made.
fn real_place(path: &str) -> Option<CanonicalDirectory> {
    CanonicalDirectory::new(codepuppy_platform::planned_path(path)?).ok()
}

impl DesktopHost {
    /// The dialog [`SystemAsk::ChooseFolder`] opened in `window` was closed: with a folder, without one, or
    /// it never came. The page where a path can be typed is there for that.
    pub(crate) fn folder_chosen(&self, window: WindowId, chosen: Result<Option<PathBuf>, SystemFailure>) {
        let mut core = self.core.borrow_mut();
        let done = match chosen {
            Ok(None) => return,
            Ok(Some(folder)) => core.open_chosen(window, folder.to_string_lossy().into_owned()),
            Err(_) => {
                core.show_folders(window);
                Err(HostError::OperationRefused(codepuppy_ui::Message::WorkspaceOpenProjectFailed))
            }
        };
        if let Err(error) = done {
            core.windows.tell(window, error);
        }
        core.kernel.redraw();
    }

    /// The dialog [`SystemAsk::SaveCopy`] opened in `window` for `file` was closed.
    pub(crate) fn copy_placed(&self, window: WindowId, file: DraftKey, place: Result<Option<PathBuf>, SystemFailure>) {
        let mut core = self.core.borrow_mut();
        let done = match place {
            Ok(None) => return,
            Ok(Some(place)) => core.copy_to(window, file, CopyPlace::chosen_now(place)),
            Err(_) => Err(HostError::OperationRefused(codepuppy_ui::Message::WorkspaceFileCopyFailed)),
        };
        if let Err(error) = done {
            core.windows.tell(window, error);
        }
        core.kernel.redraw();
    }
}
