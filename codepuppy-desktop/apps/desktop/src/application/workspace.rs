//! Workspace use cases: chats attach to workspaces, folders are chosen and closed, the workspace page
//! lists files and changes, terminals run under leases and previews follow their window.
//!
//! Everything that waits for the disk, git or a new process runs on the folder lane and is applied
//! when the lane is drained. A window without a folder stays without one: nothing here ever names
//! the data root, or any other folder, in its place.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use codepuppy_contracts::entities::McpAppViewId;
use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_platform::pty::{PtySessionSpec, interactive_shell};
use codepuppy_platform::web_surface::{McpAppBinding, PreviewSurfaces, ViewContainer};
use codepuppy_platform::{
    DrawingDesk, NativeWebViewBackend, PreviewDocumentSource, PtyError, PtyOutputChunk, PtySessionHandle, PtySize,
    WebSurfaceError, directory_identity,
};
use codepuppy_ui::components::MarkdownFile;
use codepuppy_workspace::{
    ChangesFound, CommandOutcome, DomainError, DraftKey, FileDraft, FileError, FileSave, FileVersion, FolderChange,
    FolderDisk, FolderNews, IdentityError, KeptBeside, ParkedPage, SaveOutcome, TreeFound, TreeLimits, WindowWork,
    typed_directory, ways_to,
};
use feature_workspace::{
    ChangeAction, ChangesState, FileEdit, FilesShown, FilesState, PreviewBodyView, PreviewPaneState, ProducedScope,
    RailState, ReviewShown, TextLaid, WorkspaceTab,
};

use super::receipts::{Scope, nothing};
use super::*;
use crate::composition::local::protected_for_user;
use crate::composition::projects::UserProjects;
use crate::runtime::LeaseBook;

mod answers;
mod chat_reads;
mod comments;
mod connector_apps;
mod pictures;
mod produced;
mod review;
mod terminals;
mod unsaved;
mod user_files;
pub use connector_apps::ConnectorAppsPort;
use connector_apps::has_view;
pub use user_files::UserFiles;

use crate::shell::{DropInbox, DropTarget, DroppedPaths};

/// What became of the look into a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderLook {
    /// It is on its way for the first time.
    Asked,
    Read,
    /// It cannot be read, or it is gone.
    Unreadable,
}

/// What was read of one workspace's files and changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceFacts {
    pub files: Vec<feature_workspace::FileTreeItemView>,
    /// The folders whose files were asked for, by their path; the open one is empty.
    pub folders: BTreeMap<String, FolderLook>,
    pub changes: ChangesState,
    /// Git was asked.
    pub is_git_asked: bool,
    /// Hunks of each changed path.
    pub hunks: std::collections::BTreeMap<String, Vec<feature_workspace::UnifiedDiffHunkView>>,
    /// Lines omitted at the end of a cut diff for each changed path.
    pub hunks_omitted: std::collections::BTreeMap<String, usize>,
    /// What lies beside the file it belongs to since that was saved, and why.
    pub beside: KeptBeside,
}

/// The workspace scope (`LifecycleScope::Workspace`): the open workspaces, their canonical roots,
/// the facts the engine reported and the terminals a PTY backend confirmed.
pub(super) struct WorkspaceScope {
    /// Shared with the folder lane, which attaches windows after a lookup.
    service: Arc<DesktopWorkspaces>,
    /// Shared with the preview authority and the approval check.
    roots: WorkspaceRoots,
    /// The files and the git of the open folders. Off the frame only.
    disk: codepuppy_workspace::FolderDisk,
    facts: BTreeMap<WorkspaceId, WorkspaceFacts>,
    /// The terminals each window has, keyed by workspace-unique generation.
    leases: LeaseBook,
    terminals: BTreeMap<LeaseGeneration, terminals::Terminal>,
    /// The one that had its turn on the lane last.
    last_turn: Option<LeaseGeneration>,
    /// Runs the terminals; `None` when nothing can. The registry ends a session with its lease.
    pty: Option<Arc<dyn PtySupervisor>>,
    /// Keeps the folder opened last for the next run.
    app_state: AppStateFileStore,
    /// The folders whatever works for the user writes in.
    projects: UserProjects,
    /// The user went there, and it is still to become one of those.
    taken: BTreeSet<CanonicalDirectory>,
    folders: user_files::UserFolders,
    previews: PreviewScope,
    /// The blocks of answers that are open in them.
    answers: codepuppy_preview::AnswerBlocks,
    reviews: review::TurnReviews,
    produced: produced::ProducedFiles,
    turn_files: codepuppy_workspace::TurnFiles,
    /// What is in no file yet, for the next run.
    kept: codepuppy_storage::Kept<codepuppy_workspace::UnsavedFiles>,
    /// The writes of the folder opened last and of the projects ([`HostCore::store_folders`]). What is not there yet they
    /// say themselves.
    folder_writes: codepuppy_storage::WritePace,
}

/// The preview domain and the effects its adapters still have to carry out.
struct PreviewScope {
    service: codepuppy_preview::PreviewService,
    authority: Arc<dyn codepuppy_preview::Ports>,
    effects: Vec<codepuppy_preview::Effect>,
    /// Reads the bytes of an authorised workspace file; `None` leaves the read to an adapter.
    reader: Option<Arc<dyn codepuppy_preview::PreviewReadPort>>,
    /// What shows web pages and applications; `None` leaves the panes to whoever asks for them.
    views: Option<Arc<dyn PreviewViewsPort>>,
    /// Has an office program draw the slides they show; `None` leaves them as they are.
    slides: Option<Arc<dyn codepuppy_preview::SlidesPort>>,
    /// Asks the connectors for what they show in them.
    apps: Option<Arc<dyn ConnectorAppsPort>>,
    /// Has the formulas and diagrams of answers drawn and their pictures loaded, here and in the chats; `None` leaves
    /// their source.
    drawings: Option<Arc<DrawingDesk>>,
    /// Whether any pane had a native view when `views` was last brought up to date.
    had_views: bool,
}

/// What the workspaces and the previews start from.
pub(super) struct WorkspaceStart {
    pub(super) folders: Arc<dyn codepuppy_workspace::WorkspaceFsPorts>,
    pub(super) pty: Option<Arc<dyn PtySupervisor>>,
    pub(super) roots: WorkspaceRoots,
    pub(super) default_directory: Option<CanonicalDirectory>,
    pub(super) disk: codepuppy_workspace::FolderDisk,
    pub(super) app_state: AppStateFileStore,
    pub(super) projects: UserProjects,
    pub(super) user_files: UserFiles,
    pub(super) unsaved: codepuppy_storage::UnsavedFilesStore,
    pub(super) authority: Arc<dyn codepuppy_preview::Ports>,
    pub(super) reader: Option<Arc<dyn codepuppy_preview::PreviewReadPort>>,
    pub(super) views: Option<Arc<dyn PreviewViewsPort>>,
    pub(super) slides: Option<Arc<dyn codepuppy_preview::SlidesPort>>,
    pub(super) apps: Option<Arc<dyn ConnectorAppsPort>>,
    pub(super) drawings: Option<Arc<DrawingDesk>>,
}

/// The window-local choices of the workspace page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceWindow {
    pub tab: feature_workspace::WorkspaceTab,
    pub review_shown: ReviewShown,
    pub files_shown: FilesShown,
    /// Whose files it lists of what was made.
    pub produced_scope: ProducedScope,
    /// The folder whose files the window lists, by its path; empty for the open one.
    pub folder: String,
    pub selected_change: Option<String>,
    pub selected_terminal: Option<codepuppy_contracts::primitives::LeaseId>,
    /// The text in Markdown the window shows as it is written. Any other is shown as it reads.
    pub source_of: Option<PreviewResourceRef>,
}

/// What a window keeps of the workspace page.
#[derive(Default)]
pub(crate) struct WorkspacePart {
    /// Its tab and selections.
    view: WorkspaceWindow,
    /// The line the window typed: a folder it has not opened, or what is selected of a file.
    typed: String,
    /// Where the layout last had the region of the native preview view.
    region: Option<codepuppy_preview::NativeBounds>,
    /// The text in Markdown that was read last for its preview, and that as it is drawn.
    page: Option<(Arc<str>, MarkdownFile)>,
    /// The cells the layout last had room for in a terminal.
    room: Option<PtySize>,
    /// Its terminal has the keyboard.
    has_terminal_focus: bool,
    /// Something hangs over its page, which a native view would cover.
    is_covered: bool,
    /// How far it has opened what the last turn changed.
    review: review::ReviewPart,
    /// It was brought into the default folder by itself and has been in none since.
    was_begun: bool,
    /// The views of connectors that open by themselves.
    new_views: codepuppy_preview::NewViews,
}

impl WindowPart for WorkspacePart {
    /// The layout stays as it is.
    fn forget(&mut self) -> Self {
        let (region, room, review) = (self.region, self.room, self.review.emptied());
        std::mem::replace(self, Self { region, room, review, ..Self::default() })
    }

    /// All of it is of the folder it was opened and typed in.
    fn take_back(&mut self, left: Self, stayed: bool) {
        if stayed && self.view == WorkspaceWindow::default() {
            self.view = left.view;
            put_back(&mut self.typed, left.typed);
            self.review.take_back(left.review);
        }
    }
}

impl WorkspacePart {
    pub(crate) const fn typed(&self) -> &str {
        self.typed.as_str()
    }
}

/// The folder a window was attached to, or why it was not.
pub(super) type FolderFound = Result<(WorkspaceId, CanonicalDirectory), HostError>;

/// What the workspaces and the previews do for others, and for their own receipts.
pub(super) enum WorkspaceEffect {
    /// The folder `window` opens next was looked up.
    FolderFound { window: WindowId, found: FolderFound },
    /// The folder that was typed or chosen in `window` was looked up. When it is there the window goes on
    /// on the page `then`.
    DirectoryFound { window: WindowId, found: FolderFound, then: Option<Surface> },
    /// The folder of the last run was looked up for the windows a start has.
    LastFolderFound(Vec<(WindowId, (WorkspaceId, CanonicalDirectory))>),
    /// The preview domain is told. It refuses what no pane waits for any more.
    Preview(codepuppy_preview::Command),
    /// These files of `workspace` changed: every pane that shows one reads it again.
    FilesChanged { workspace: WorkspaceId, changed: ChangedFiles },
    /// The screen of this terminal is another one now.
    TerminalDrawn(LeaseId),
    /// The folder a window is in is a project of the user now.
    ProjectOpened(CanonicalDirectory),
}

/// Which files changed.
pub(super) enum ChangedFiles {
    One(String),
    Reported(FolderNews),
}

impl ChangedFiles {
    fn names(&self, path: &str) -> bool {
        match self {
            Self::One(changed) => changed == path,
            Self::Reported(news) => news.names(path),
        }
    }
}

/// The native views of the preview panes.
pub trait PreviewViewsPort: Send + Sync {
    /// Where the views load their documents from, on any thread.
    fn serve_documents(&self, source: Arc<dyn PreviewDocumentSource>);
    /// The documents the views show as they are laid out, and what they play.
    fn laid_out_formats(&self) -> Vec<codepuppy_preview::PageFormat> {
        Vec::new()
    }
    /// The documents a view laid out since this was asked last, or could not (`false`).
    fn layouts_ended(&self) -> Vec<(WindowId, Sha256Digest, bool)> {
        Vec::new()
    }
    /// Opens, places, hides and closes the view of every window as its pane in `panes` says. Returns the
    /// views that could not be shown.
    fn follow_panes(&self, panes: &codepuppy_preview::Snapshot) -> Vec<(WindowId, WebSurfaceError)>;
    /// Has the view of `window`, if it has one, drawn in `container`. Called on the thread that draws.
    fn draw_in(&self, window: WindowId, container: &dyn ViewContainer);
    /// Plays the recording the view of `window` has laid out from `seconds` on.
    fn play_from(&self, _window: WindowId, _seconds: u32) {}
}

/// The window shows no file that it could edit, or not any more.
const NOTHING_TO_EDIT: HostError = HostError::Workspace(DomainError::File(FileError::NoText));
/// How long what runs in a terminal may take to end once the host gives the terminal back itself.
const TERMINAL_GRACE: Duration = Duration::from_secs(2);

/// Names what nobody writes, as it is at the time.
type Protected = Arc<dyn Fn() -> ProtectedRoots + Send + Sync>;

/// Whether the fence keeps a place closed now. It looks at the disk. Off the frame only.
fn closes(protected: &Protected) -> impl Fn(&CanonicalDirectory) -> bool + use<> {
    let roots = protected_for_user(protected());
    move |place| roots.closes(place)
}

/// One look at a workspace's folder: its tree, or its changes with the diff of those its windows chose.
struct Look {
    disk: FolderDisk,
    at: LookAt,
}

enum LookAt {
    /// The files of these folders and of the open one.
    Tree {
        folders: BTreeSet<String>,
        limits: TreeLimits,
        protected: Protected,
    },
    Changes {
        selected: BTreeSet<String>,
    },
}

/// What a look found, with what lies beside the files because another program wrote it.
struct Found {
    beside: KeptBeside,
    part: FoundPart,
}

/// A part that could not be read leaves what the page already shows, but not that there is nothing.
enum FoundPart {
    Tree(BTreeSet<String>, Result<TreeFound, DomainError>),
    Changes(Result<ChangesFound, DomainError>),
}

impl Look {
    fn run(self, root: &CanonicalDirectory) -> Found {
        let part = match self.at {
            LookAt::Tree { folders, limits, protected } => {
                let found = self.disk.tree(root, &folders, &limits, &closes(&protected));
                FoundPart::Tree(folders, found)
            }
            LookAt::Changes { selected } => FoundPart::Changes(self.disk.changes(root, &selected)),
        };
        Found { beside: self.disk.beside(root), part }
    }
}

impl WorkspaceScope {
    /// Who asks the connectors of the engine, if anything here can.
    pub(super) const fn connector_apps(&self) -> Option<&Arc<dyn ConnectorAppsPort>> {
        self.previews.apps.as_ref()
    }

    /// The view of a connector the preview of `window` is on, and the room it has there.
    pub(super) fn connector_view_in(
        &self,
        window: WindowId,
    ) -> Option<(McpAppViewId, Option<codepuppy_preview::NativeBounds>)> {
        let pane = self.previews.service.pane(window)?;
        let is_there = matches!(pane.status, codepuppy_preview::PreviewStatus::Ready(_));
        let PreviewResourceRef::McpAppView { view_id } = &pane.current().filter(|_| is_there)?.resource else {
            return None;
        };
        Some((view_id.clone(), pane.native.placement.map(|placed| placed.bounds)))
    }

    /// Whether `window` has something typed into `file`.
    fn is_edited(&self, window: WindowId, file: &DraftKey) -> bool {
        self.service.with_work(window, |work| work.drafts.contains_key(file))
    }

    /// What the preview of `window` is on.
    fn shown_resource(&self, window: WindowId) -> Option<PreviewResourceRef> {
        self.previews.service.pane(window)?.current().map(|shown| shown.resource.clone())
    }

    /// The leases `window` holds now.
    pub(super) fn leases_of(&self, window: WindowId) -> Vec<ResourceLease> {
        let held = self.leases.owned_by(&LeaseOwner::Window { id: window });
        held.into_iter().map(|held| held.lease).collect()
    }

    /// Attaches `window` to the workspace of `directory` on this thread. It is a project of the user when they
    /// went there `by_user`.
    pub(super) fn attach(
        &self,
        directory: &CanonicalDirectory,
        window: WindowId,
        by_user: bool,
    ) -> Result<(WorkspaceId, CanonicalDirectory), HostError> {
        let make = self.folders.maker();
        let attached = make(directory.as_str());
        let attached = attached.and_then(|()| attach_window(&self.service, directory.as_str(), window));
        let attached = opened(attached, by_user.then_some(&self.projects));
        self.sync_roots();
        if let Ok((_, folder)) = &attached {
            self.service.last_folder_is(folder.clone());
        }
        attached
    }

    /// Nothing was removed after [`HostCore::workspaces_cleared`]: what is stored of the folders is read again.
    pub(super) fn folders_returned(&mut self) {
        self.folders.unread();
    }

    /// `look` into `workspace` is on its way.
    fn is_looked_at(&mut self, workspace: &WorkspaceId, folders: Option<BTreeSet<String>>) {
        let facts = self.facts.entry(workspace.clone()).or_default();
        match folders {
            Some(folders) => {
                for folder in folders {
                    facts.folders.entry(folder).or_insert(FolderLook::Asked);
                }
            }
            None => facts.is_git_asked = true,
        }
    }

    /// What hands files to other applications, if anything here can.
    pub(super) fn system_files(&self) -> Option<Arc<dyn codepuppy_platform::system::files::SystemFilesPort>> {
        self.folders.system()
    }

    pub(super) fn app_state(&self) -> AppStateFileStore {
        self.app_state.clone()
    }

    /// The data root was emptied, and which folder the windows went to last goes with it, as do the projects.
    pub(super) fn forget_last_folder(&self) {
        self.service.take_unstored_folder();
        self.projects.forget();
    }

    /// Nothing was removed: `window` finds `page`, which a clear took from it, in the folder it left meanwhile.
    pub(super) fn park_again(&self, window: WindowId, folder: &WorkspaceId, page: &WorkspacePart) {
        self.service.with_work(window, |work| {
            let Some(parked) = work.parked.get_mut(folder) else { return };
            let previewed = parked.previewed.take();
            if *parked == ParkedPage::default() {
                *parked = park_page(page.view.clone(), None, page.typed.clone());
            }
            parked.previewed = previewed;
        });
    }

    pub(super) fn start(parts: WorkspaceStart, fence: &EpochFence) -> Self {
        let WorkspaceStart {
            folders,
            pty,
            roots,
            default_directory,
            disk,
            app_state,
            projects,
            user_files,
            unsaved,
            authority,
            reader,
            views,
            slides,
            apps,
            drawings,
        } = parts;
        let mut previews = codepuppy_preview::PreviewService::new(fence.account_epoch, fence.engine_generation);
        if let Some(views) = &views {
            previews.lay_out_documents(views.laid_out_formats());
            views.serve_documents(Arc::new(previews.documents()));
        }
        let folders = HostWorkspaces { folders, pty: pty.clone() };
        Self {
            service: Arc::new(
                WorkspaceService::new(folders, IdentityOptions::default()).starting_in(default_directory),
            ),
            roots,
            disk,
            facts: BTreeMap::new(),
            leases: LeaseBook::default(),
            terminals: BTreeMap::new(),
            last_turn: None,
            pty,
            app_state,
            projects,
            taken: BTreeSet::new(),
            folders: user_files::UserFolders::new(user_files),
            previews: PreviewScope {
                service: previews,
                authority,
                effects: Vec::new(),
                reader,
                views,
                slides,
                apps,
                drawings,
                had_views: false,
            },
            answers: codepuppy_preview::AnswerBlocks::default(),
            reviews: review::TurnReviews::default(),
            produced: produced::ProducedFiles::default(),
            turn_files: codepuppy_workspace::TurnFiles::default(),
            kept: codepuppy_storage::Kept::new(unsaved),
            folder_writes: codepuppy_storage::WritePace::default(),
        }
    }

    /// The domain, which its lanes share.
    pub(super) const fn service(&self) -> &Arc<DesktopWorkspaces> {
        &self.service
    }

    /// The open workspaces.
    pub(super) fn snapshot(&self) -> WorkspaceSnapshot {
        self.service.snapshot()
    }

    pub(super) fn is_root_open(&self, directory: &CanonicalDirectory) -> bool {
        self.roots.is_open(directory)
    }

    /// Where whoever is in no project is.
    pub(super) const fn default_folder(&self) -> Option<&CanonicalDirectory> {
        self.folders.default_folder()
    }

    /// What leads to the folder of `next` and looks at the disk for that. The assistant is asked where it happened when
    /// that is in a project of the user, and else where whoever is in no project is.
    fn way_to(
        &self,
        next: &Opening,
    ) -> impl FnOnce(CanonicalDirectory) -> Result<CanonicalDirectory, HostError> + Send + use<> {
        let projects = matches!(next, Opening::Question { .. }).then(|| self.projects.clone());
        let (make, default) = (self.folders.maker(), self.default_folder().cloned());
        move |folder| {
            let is_in_none = projects.is_some_and(|projects| !projects.holds(&folder));
            let folder = default.filter(|_| is_in_none).unwrap_or(folder);
            make(folder.as_str()).map(|()| folder)
        }
    }

    /// Where a new window starts, and whether the user named that.
    pub(super) fn first_folder(&self) -> Option<(CanonicalDirectory, bool)> {
        self.service.first_folder()
    }

    pub(super) const fn terminals(&self) -> Option<&Arc<dyn PtySupervisor>> {
        self.pty.as_ref()
    }

    /// What shows web pages and applications in the previews.
    pub(super) const fn preview_views(&self) -> Option<&Arc<dyn PreviewViewsPort>> {
        self.previews.views.as_ref()
    }

    /// Who has the formulas and diagrams of answers drawn, and their pictures loaded.
    pub(super) const fn drawings(&self) -> Option<&Arc<DrawingDesk>> {
        self.previews.drawings.as_ref()
    }

    /// Whether `window` has a recording open that can be played from a time.
    pub(super) fn has_recording(&self, window: WindowId) -> bool {
        self.previews.service.has_recording(window)
    }

    /// What the preview pane of `window` shows.
    pub(super) fn pane(&self, window: WindowId) -> Option<codepuppy_preview::PaneSnapshot> {
        self.previews.service.pane(window)
    }

    /// Shares the open workspaces with the preview authority and the approval check.
    fn sync_roots(&self) {
        let open = self.service.snapshot().open;
        self.roots.replace(open.into_iter().map(|open| (open.id, open.directory)));
    }

    /// Takes a closed `window` out of every workspace; the domain takes back the leases it held.
    pub(super) fn leave(&mut self, window: WindowId) {
        // Detaching a closed window from every workspace cannot fail.
        if let Ok(outcome) = self.service.handle(WorkspaceCommand::CloseWindow { window }) {
            self.forget_released(&outcome);
        }
        self.drop_terminals(window, None);
        self.sync_roots();
    }

    /// Of the workspaces `window` is attached to it shows `workspace` now. The terminals it has in the
    /// others go on running.
    fn show_only(&mut self, window: WindowId, workspace: WorkspaceId) {
        // Showing a workspace the window is attached to cannot fail.
        if let Ok(outcome) = self.service.handle(WorkspaceCommand::SwitchActive { workspace, window }) {
            self.forget_released(&outcome);
        }
        self.sync_roots();
    }

    /// Leases a workspace released belong to no window any more, and a workspace that closed with its
    /// last window has no files and changes to show: opened again it is a new one.
    fn forget_released(&mut self, outcome: &CommandOutcome) {
        for lease in &outcome.released {
            self.leases.release(lease.lease_id, lease.generation);
            self.terminals.remove(&lease.generation);
        }
        for closed in &outcome.closed {
            self.facts.remove(closed);
        }
    }

    /// Gives `lease` back, which ends what runs under it.
    fn release_terminal(&mut self, workspace: &WorkspaceId, lease: &ResourceLease) -> Result<(), HostError> {
        let outcome = self.service.handle(WorkspaceCommand::ReleaseLease {
            workspace: workspace.clone(),
            lease: lease.lease_id,
            generation: lease.generation,
        })?;
        self.forget_released(&outcome);
        // The lease is gone either way; what ran under it may not be.
        if outcome.release_failures.is_empty() { Ok(()) } else { Err(DomainError::ReleaseFailed.into()) }
    }

    /// The file of its own folder that the preview of `window` is on, with `chat` the one it is in, unless
    /// it may not be shown. What the user typed and is not in it is shown whatever became of the file.
    fn shown_file(&self, window: WindowId, chat: Option<&ChatSlot>) -> Option<DraftKey> {
        use codepuppy_preview::PreviewStatus::{BlockedNotAuthorised, IntegrityMismatch};
        let chat = chat?;
        let pane = self.previews.service.pane(window)?;
        let PreviewResourceRef::WorkspaceFile { workspace_id, relative_path } = &pane.current()?.resource else {
            return None;
        };
        let key = DraftKey { directory: chat.directory.clone(), path: relative_path.clone() };
        let may_be_shown = || {
            !matches!(pane.status, BlockedNotAuthorised | IntegrityMismatch)
                || self.service.with_work(window, |work| work.is_changed(&key))
        };
        (*workspace_id == chat.workspace && may_be_shown()).then_some(key)
    }
}

impl Own<'_, WorkspaceScope> {
    /// [`WorkspaceScope::shown_file`] of `window` in the chat it is in.
    fn file_in(&self, window: WindowId) -> Option<DraftKey> {
        self.shown_file(window, self.chat(window))
    }

    /// Whether some window is in `workspace`.
    fn is_seen(&self, workspace: &WorkspaceId) -> bool {
        self.windows().into_iter().any(|window| self.chat(window).is_some_and(|chat| chat.workspace == *workspace))
    }

    /// Lets `act` have what `window` is in the middle of, and the line it types in.
    fn typing<R>(&mut self, window: WindowId, act: impl FnOnce(&mut WindowWork, &mut String) -> R) -> Option<R> {
        let (scope, part) = self.both(window)?;
        Some(scope.service.with_work(window, |work| act(work, &mut part.typed)))
    }

    /// Gives the typed line back to the page. A `window` that closes has it go to what it was typed for.
    pub(super) fn type_for_page(&mut self, window: WindowId) {
        self.typing(window, WindowWork::type_for_page);
    }

    /// `window` typed `text` in the line of its workspace page.
    pub(super) fn type_in_workspace(&mut self, window: WindowId, text: String) {
        self.typing(window, |work, typed| {
            work.type_line(&text);
            *typed = text;
        });
    }

    /// Gives back the terminals of every window, each ending what runs in it.
    pub(super) fn release_terminals(&mut self) {
        for window in self.windows() {
            for held in self.leases.owned_by(&LeaseOwner::Window { id: window }) {
                // A session that could not be released is still the supervisor's, which ends it.
                self.release_terminal(&held.workspace, &held.lease).ok();
                self.leases.release(held.lease.lease_id, held.lease.generation);
            }
        }
        self.terminals.clear();
    }

    /// What was typed in the file `window` shows, in a window that closed since, is there again, and what is typed
    /// goes to no file it does not show.
    fn follow_preview(&mut self, window: WindowId) {
        let shown = self.file_in(window);
        if let Some(shown) = &shown {
            self.service.take_up(window, shown);
        }
        self.typing(window, |work, typed| work.shows(shown.as_ref(), typed));
    }

    /// `path` in the folder of `window`.
    fn draft_key(&self, window: WindowId, path: String) -> Result<DraftKey, HostError> {
        Ok(DraftKey { directory: self.chat(window).ok_or(NOTHING_TO_EDIT)?.directory.clone(), path })
    }

    /// Lets `change` have the draft of `path` in `window`.
    fn change_draft(
        &mut self,
        window: WindowId,
        path: String,
        change: impl FnOnce(&mut FileDraft),
    ) -> Result<(), HostError> {
        let (key, shown) = (self.draft_key(window, path)?, self.file_in(window));
        (self.typing(window, |work, typed| work.edit(&key, shown.as_ref(), typed, change)) == Some(true))
            .then_some(())
            .ok_or(NOTHING_TO_EDIT)
    }

    /// The draft of `key` was opened for `window`, which may have gone on to something else meanwhile.
    fn draft_opened(&mut self, window: WindowId, key: &DraftKey, draft: FileDraft) {
        if self.file_in(window).as_ref() == Some(key) {
            self.typing(window, |work, typed| work.begin_edit(key, draft, typed));
        }
    }

    /// `save`, of a file of `workspace`, ended. The editor says why something is not in its file; the window
    /// does while it shows something else.
    fn save_settled(
        &mut self,
        window: WindowId,
        workspace: WorkspaceId,
        save: FileSave,
        outcome: SaveOutcome,
        effects: &mut Effects,
    ) -> Option<HostError> {
        let key = save.file().clone();
        let error = match self.both(window) {
            Some((scope, part)) => scope.service.save_ended(window, save, outcome, &mut part.typed),
            None => self.service.save_ended(window, save, outcome, &mut String::new()),
        };
        if let Some(error) = error {
            let is_said = self.shows(window, Surface::Workspace) && self.file_in(window).as_ref() == Some(&key);
            return (!is_said).then(|| DomainError::from(error).into());
        }
        effects.look_again(WorkspaceEffect::FilesChanged { workspace, changed: ChangedFiles::One(key.path) });
        None
    }

    /// Keeps what a look found while some window still shows its workspace.
    fn show_found(&mut self, workspace: &WorkspaceId, found: Found) -> Option<HostError> {
        if !self.is_seen(workspace) {
            return None;
        }
        let facts = self.facts.entry(workspace.clone()).or_default();
        facts.beside = found.beside;
        match found.part {
            FoundPart::Tree(asked, Ok(TreeFound { rows, protected })) => {
                let (files, folders) = workspace_binding::tree_items(rows, &protected, asked);
                // Another look into those that are asked for only now is on its way.
                facts.folders.retain(|folder, look| *look == FolderLook::Asked && !folders.contains_key(folder));
                facts.folders.extend(folders);
                facts.files = files;
            }
            FoundPart::Changes(Ok(ChangesFound { changes, shown })) => {
                facts.changes = workspace_binding::change_items(changes);
                // A diff kept for a file that changed since would show what is no longer there.
                facts.hunks.clear();
                facts.hunks_omitted.clear();
                for (path, raw_hunks) in shown {
                    let (hunks, omitted) = workspace_binding::hunks_with_omitted(raw_hunks);
                    facts.hunks.insert(path.clone(), hunks);
                    if omitted > 0 {
                        facts.hunks_omitted.insert(path, omitted);
                    }
                }
            }
            FoundPart::Tree(asked, Err(error)) => {
                for (folder, look) in &mut facts.folders {
                    if *look == FolderLook::Asked && asked.contains(folder) {
                        *look = FolderLook::Unreadable;
                    }
                }
                return Some(error.into());
            }
            FoundPart::Changes(Err(error)) => {
                facts.changes.not_read(workspace_binding::error_message(&error));
                return Some(error.into());
            }
        }
        None
    }

    /// The page state of `window`, if that is open.
    fn view(&mut self, window: WindowId) -> Result<&mut WorkspaceWindow, HostError> {
        self.window(window).map(|part| &mut part.view).ok_or(HostError::UnknownWindow)
    }
}

/// `look` into the folder of `chat`.
fn look_job(chat: ChatSlot, look: Look) -> Job<WorkspaceScope> {
    folder_job(move || {
        let found = look.run(&chat.directory);
        Box::new(move |own, _, _| own.show_found(&chat.workspace, found))
    })
}

/// `work` on the folders and files of the computer, which are the user's whoever is signed in by then.
fn folder_job(work: impl FnOnce() -> Settle<WorkspaceScope> + Send + 'static) -> Job<WorkspaceScope> {
    Job::on(LaneName::Folder, work).within(&[])
}

/// Reads the bytes of one preview, on a lane, obeying a read policy and cancellation token.
type PreviewSource = Box<
    dyn FnOnce(
            codepuppy_preview::ReadLimit,
            &codepuppy_preview::CancellationToken,
        ) -> Result<Option<codepuppy_preview::ReadPart>, codepuppy_preview::PreviewReadError>
        + Send,
>;

/// The clock by which an open folder is due to be named to its engine again.
fn now_ms(clock: &dyn ClockPort) -> u64 {
    clock.monotonic().nanos() / 1_000_000
}

impl HostCore {
    pub(super) fn workspace_effect(&mut self, effect: WorkspaceEffect) -> Result<(), HostError> {
        match effect {
            WorkspaceEffect::FolderFound { window, found } => self.folder_found(window, found),
            WorkspaceEffect::DirectoryFound { window, found, then } => {
                return self.directory_found(window, found, then);
            }
            WorkspaceEffect::LastFolderFound(found) => self.last_folder_found(found),
            WorkspaceEffect::Preview(command) => return self.preview(command).map(drop),
            WorkspaceEffect::FilesChanged { workspace, changed } => {
                self.own::<WorkspaceScope>().check_produced(&workspace, |path| changed.names(path));
                self.read_files_again(&workspace, |path| changed.names(path));
            }
            WorkspaceEffect::TerminalDrawn(lease) => self.terminal_drawn(lease),
            WorkspaceEffect::ProjectOpened(folder) => self.open_in_engine(folder),
        }
        Ok(())
    }

    /// Looks up which of `paths`, dropped on `window` for `target`, are folders, and leaves both in `inbox`.
    pub(super) fn sort_dropped(
        &mut self,
        window: WindowId,
        target: DropTarget,
        paths: Vec<PathBuf>,
        inbox: DropInbox,
    ) -> Result<(), HostError> {
        let look_up = move || -> Settle<WorkspaceScope> {
            let (folders, files) = paths.into_iter().partition(|path| directory_identity(path).is_ok());
            Box::new(move |_, _, _| {
                let mut inbox = inbox.lock().unwrap_or_else(PoisonError::into_inner);
                inbox.push(DroppedPaths { target, folders, files });
                None
            })
        };
        Ok(self.submit(folder_job(look_up).asked_in(window))?)
    }

    /// The data root was emptied: facts, local listings and open previews go.
    pub(super) fn workspaces_cleared(&mut self) {
        self.workspace.facts.clear();
        self.workspace.taken.clear();
        self.workspace.folders.forget();
        self.workspace.reviews.clear();
        self.workspace.produced.clear();
        self.workspace.turn_files.clear();
        // Reads and views asked for before the clear are dropped; the closes below are kept so the
        // native views go.
        self.workspace.previews.effects.clear();
        for window in self.windows.ids() {
            // A window with nothing open has nothing to close.
            self.preview(codepuppy_preview::Command::Close { window }).ok();
        }
    }

    /// Tells the engine that runs which folders the windows have open, each when its turn comes, so that it
    /// does not take them for idle. None is started or kept for it.
    pub(super) fn report_viewed_folders(&mut self, engine: &Arc<LazyEngine>) {
        let generation = self.server.generation();
        if engine.running_generation() != Some(generation) {
            return;
        }
        let due = self.workspace.service.viewed_folders_due(now_ms(self.kernel.clock.as_ref()));
        if due.is_empty() {
            return;
        }
        let (engine, clock) = (Arc::clone(engine), Arc::clone(&self.kernel.clock));
        let tell = move || -> Settle<WorkspaceScope> {
            let left = engine.folders_viewed(generation, due);
            Box::new(move |own, standing, _| {
                // Another engine is told of every folder.
                if standing.is_current() {
                    own.service.views_not_taken(&left, now_ms(clock.as_ref()));
                }
                None
            })
        };
        if self.submit(Job::on(LaneName::Engine, tell).within(&[Scope::Engine]).draws_what_it_says()).is_err() {
            self.workspace.service.views_unknown();
        }
    }

    /// The chat of `window`, as the workspace knows its file by.
    fn file_shown_in(&self, window: WindowId) -> Option<DraftKey> {
        self.workspace.shown_file(window, self.windows.get(&window)?.chat.as_ref())
    }

    /// [`Self::store_kept`] for the folder opened last, where the next start goes on, and for the projects the user
    /// opened or closed, which its engines are made from.
    pub(super) fn store_folders(&mut self) -> bool {
        let now = self.kernel.clock.monotonic();
        let WorkspaceScope { service, projects, app_state, folder_writes, .. } = &mut self.workspace;
        if !folder_writes.is_free(now) || !service.owes_folder() && !projects.owes() {
            return false;
        }
        let (service, projects, store) = (Arc::clone(service), projects.clone(), app_state.clone());
        let write = move || -> Settle<WorkspaceScope> {
            let last = service.take_unstored_folder().map(|folder| {
                let stored = store.update(AppStateCommand::SetLastActiveWorkspace(folder.clone()));
                stored.map_err(|_| service.keep_unstored_folder(folder))
            });
            let is_stored = projects.store() && !matches!(last, Some(Err(())));
            Box::new(move |own, _, _| {
                if let Some(Ok(state)) = last {
                    own.folders.know(state.recent_workspaces);
                }
                own.folder_writes.ended(now, is_stored);
                None
            })
        };
        // One the lane has no room for is offered with the next poll.
        let write = folder_job(write).lost_untold().by_itself();
        if self.submit(write.if_lost(|own, _, _| own.folder_writes.not_begun())).is_err() {
            return false;
        }
        self.workspace.folder_writes.begins();
        true
    }

    /// Brings every window that shows the chats and is in no folder into the default one, so that nobody has to
    /// choose one before they write. Where there is none, or it cannot be made, that of the last run stands in.
    pub(super) fn begin_in_a_folder(&mut self) {
        let Some(default) = self.workspace.folders.default_folder().cloned() else {
            return self.restore_last_folder();
        };
        if self.links.pending() > 0 {
            return;
        }
        let is_nowhere = |state: &WindowState| state.is_in_chat() && state.chat.is_none() && state.opening.is_empty();
        for window in self.windows.ids() {
            if !self.windows.get(&window).is_some_and(is_nowhere) {
                continue;
            }
            let mut own = self.own::<WorkspaceScope>();
            let Some(part) = own.window(window) else { continue };
            if std::mem::replace(&mut part.was_begun, true) {
                self.restore_last_folder();
            } else if self.start.is_staged() {
                if let Some(state) = self.windows.get_mut(&window) {
                    state.opening.push_back(Opening::Folder { directory: default.clone(), by_user: false });
                }
                self.open_waiting(window);
            } else {
                let found = self.workspace.attach(&default, window, false);
                self.begun(window, found);
            }
        }
    }

    /// The folder a window begins in was looked up.
    fn begun(&mut self, window: WindowId, found: FolderFound) {
        let is_default = self.windows.get(&window).is_some_and(|state| state.parts.workspace().was_begun);
        match found {
            Ok((workspace, directory)) => self.take_folder(window, workspace, directory),
            Err(error) if is_default => self.windows.tell(window, error),
            // The one the start named is not there: the window begins like one nobody named a folder for.
            Err(_) => {}
        }
    }

    /// Opens the folder of the last run again, once, in the windows a start without a folder and without
    /// a link has. A user who had none open gets none (ADR-025#workspace).
    fn restore_last_folder(&mut self) {
        let windows = self.windows.ids();
        if windows.is_empty() || !self.workspace.service.start_restoring() {
            return;
        }
        if self.links.pending() > 0
            || self.windows.values().any(|state| state.chat.is_some() || !state.opening.is_empty())
        {
            return;
        }
        let (store, service) = (self.workspace.app_state.clone(), Arc::clone(&self.workspace.service));
        let find = move || -> Settle<WorkspaceScope> {
            let last = store.read().ok().and_then(|document| document.state().last_active_workspace);
            let attach = |folder: CanonicalDirectory| {
                let attached = |window| Some((window, attach_window(&service, folder.as_str(), window).ok()?));
                windows.into_iter().filter_map(attached).collect()
            };
            // One that is gone or cannot be read now stays stored: it may be there the next time.
            let found: Vec<_> = last.map(attach).unwrap_or_default();
            Box::new(move |_, _, effects| {
                effects.look_again(WorkspaceEffect::LastFolderFound(found));
                None
            })
        };
        // Without a place in the queue the user chooses the folder, as they do without a last one.
        self.submit(folder_job(find)).ok();
    }

    /// Lets the windows the last folder was looked up for into it. One that closed leaves it again, one
    /// that is in another folder meanwhile stays there; one that still waits for another goes on to that
    /// from it.
    fn last_folder_found(&mut self, found: Vec<(WindowId, (WorkspaceId, CanonicalDirectory))>) {
        self.workspace.sync_roots();
        for (window, (workspace, directory)) in found {
            let Some(state) = self.windows.get(&window) else {
                self.workspace.leave(window);
                continue;
            };
            match &state.chat {
                None => {
                    self.workspace.service.folder_restored(&directory);
                    self.enter_chat(window, workspace, directory, None);
                }
                Some(chat) if chat.workspace != workspace && state.opening.is_empty() => {
                    let stays = chat.workspace.clone();
                    self.workspace.show_only(window, stays);
                }
                Some(_) => {}
            }
        }
    }

    /// Opens what `window` was asked to and has not opened yet, in the order it was asked. A staged
    /// start looks a folder up on its own lane; whatever was asked after it waits, so the window ends
    /// where the last request takes it.
    pub(super) fn open_waiting(&mut self, window: WindowId) {
        let staged = self.start.is_staged();
        while let Some(state) = self.windows.get_mut(&window)
            && !state.looking_up
        {
            let Some(next) = state.opening.front() else { return };
            let projects = next.is_by_user().then(|| self.workspace.projects.clone());
            let way = self.workspace.way_to(next);
            let Some(directory) = next.folder().filter(|_| staged) else {
                match state.opening.pop_front() {
                    Some(Opening::Link { route, by_user }) => {
                        self.land(window, &route, by_user);
                    }
                    Some(Opening::File { folder, path }) => {
                        let found = self.workspace.attach(&folder, window, true);
                        self.file_folder_found(window, path, found);
                    }
                    Some(Opening::Question { folder, question }) => {
                        let found = way(folder).and_then(|folder| self.workspace.attach(&folder, window, false));
                        self.ask_assistant(window, question, found);
                    }
                    Some(Opening::Folder { .. }) | None => {}
                }
                continue;
            };
            let service = Arc::clone(&self.workspace.service);
            let lookup = move || -> Settle<WorkspaceScope> {
                let found = way(directory).and_then(|folder| attach_window(&service, folder.as_str(), window));
                let found = opened(found, projects.as_ref());
                Box::new(move |_, _, effects| {
                    effects.look_again(WorkspaceEffect::FolderFound { window, found });
                    None
                })
            };
            let lookup = folder_job(lookup).asked_in(window).lost_untold().if_lost(move |_, _, effects| {
                effects.look_again(WorkspaceEffect::FolderFound { window, found: Err(HostError::Interrupted) });
            });
            match self.queue(lookup) {
                Ok(()) => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.looking_up = true;
                    }
                }
                // Offered again on the next poll.
                Err(TaskSubmitError::QueueFull) => return,
                Err(stopped) => self.folder_settled(window, Err(stopped.into())),
            }
        }
    }

    /// The lookup of the folder `window` opens next ended.
    fn folder_found(&mut self, window: WindowId, found: FolderFound) {
        self.folder_settled(window, found);
        self.open_waiting(window);
    }

    fn folder_settled(&mut self, window: WindowId, found: FolderFound) {
        let Some(state) = self.windows.get_mut(&window) else {
            // The window closed during the lookup, which attached it all the same.
            return self.workspace.leave(window);
        };
        state.looking_up = false;
        let asked = state.opening.pop_front();
        self.workspace.sync_roots();
        match (asked, found) {
            (Some(Opening::Folder { .. }), found) => self.begun(window, found),
            (Some(Opening::Link { route, .. }), Ok(folder)) => {
                self.arrive(window, &route, Some(folder));
            }
            (Some(Opening::File { path, .. }), found) => self.file_folder_found(window, path, found),
            (Some(Opening::Question { question, .. }), found) => self.ask_assistant(window, question, found),
            // Nothing was waiting for the answer of a link any more, so the window says it.
            (Some(Opening::Link { .. }), Err(error)) => {
                self.windows.tell(window, error);
            }
            (None, _) => {}
        }
        self.kernel.redraw();
    }

    /// Applies a preview command and keeps the effects for the native view and read adapters. An
    /// authorised workspace file is read through the preview reader, on the background worker, and a
    /// text of a message from the timeline that has it; every other effect is left for its adapter.
    pub(super) fn preview(
        &mut self,
        command: codepuppy_preview::Command,
    ) -> Result<codepuppy_preview::Outcome, HostError> {
        let concerns = command.window();
        let outcome = self.apply_preview(command)?;
        let mut failed = Vec::new();
        for effect in &outcome.effects {
            if let codepuppy_preview::Effect::Fetch { window, request, grant, check } = effect
                && let Some(source) = self.preview_source(grant)
            {
                // A read the lane cannot take now fails at once; the pane says so.
                if self.read_preview(*window, *request, source, check.clone()).is_err() {
                    failed.push(codepuppy_preview::Command::FetchFailed { window: *window, request: *request });
                }
                continue;
            }
            match (effect, self.workspace.previews.reader.is_some()) {
                (codepuppy_preview::Effect::ConvertOffice(job), true) => {
                    let (window, request) = (job.window, job.request);
                    if self.convert_document(job.clone()).is_err() {
                        failed.push(codepuppy_preview::Command::OfficeFailed { window, request });
                    }
                }
                (codepuppy_preview::Effect::DecodePicture(job), true) => {
                    if self.decode_picture(job.clone()).is_err() {
                        failed.push(picture_of(job, None));
                    }
                }
                (codepuppy_preview::Effect::PlayFrom { window, seconds }, _) => {
                    self.workspace.previews.views.iter().for_each(|views| views.play_from(*window, *seconds));
                }
                (codepuppy_preview::Effect::DrawSlides(job), _) => {
                    if self.draw_slides(job.clone()).is_err() {
                        failed.push(slides_of(job, None));
                    }
                }
                (other, _) => {
                    if let (codepuppy_preview::Effect::CancelConversion { request, .. }, Some(slides)) =
                        (other, &self.workspace.previews.slides)
                    {
                        slides.stop(*request);
                    }
                    self.workspace.previews.effects.push(other.clone());
                }
            }
        }
        for next in failed {
            if let Ok(next) = self.apply_preview(next) {
                self.workspace.previews.effects.extend(next.effects);
            }
        }
        // A file that is not shown any more is not typed in either.
        self.windows.ids().into_iter().for_each(|window| self.own::<WorkspaceScope>().follow_preview(window));
        concerns.map_or_else(|| self.kernel.redraw(), |window| self.windows.redraw(window));
        Ok(outcome)
    }

    /// What reads the bytes `grant` is for: the reader those of a file, and the timeline has the text of a
    /// message. `None` leaves the read to another adapter.
    fn preview_source(&self, grant: &codepuppy_preview::ReadGrant) -> Option<PreviewSource> {
        if let Some((_, text)) = self.workspace.answers.text_of(&grant.resource) {
            return Some(Box::new(move |_, cancel| {
                Ok((!cancel.is_cancelled()).then(|| codepuppy_preview::ReadPart {
                    chunks: vec![text.into_bytes()],
                    more: false,
                    ..codepuppy_preview::ReadPart::default()
                }))
            }));
        }
        if let Some(source) = self.given_source(&grant.resource) {
            return Some(source);
        }
        // Only a part of a message has such a text; the authority is asked about nothing else again.
        if let Some(text) = self.message_text(&grant.resource)
            && self.workspace.previews.authority.authorise(&grant.resource, &grant.fence).is_err()
        {
            let text = text.to_owned();
            return Some(Box::new(move |_, cancel| {
                Ok((!cancel.is_cancelled()).then(|| codepuppy_preview::ReadPart {
                    chunks: vec![text.into_bytes()],
                    more: false,
                    ..codepuppy_preview::ReadPart::default()
                }))
            }));
        }
        let is_file = grant.location.is_some() && matches!(grant.resource, PreviewResourceRef::WorkspaceFile { .. });
        let reader = self.workspace.previews.reader.clone().filter(|_| is_file)?;
        let grant = grant.clone();
        Some(Box::new(move |limit, cancel| reader.read_bounded(&grant, limit, cancel)))
    }

    /// Has the files lane read the bytes the pane of `window` waits for, check them and put them together. Only
    /// what came of it reaches this thread, and a pane that waits for another read by then ignores it.
    fn read_preview(
        &mut self,
        window: WindowId,
        request: codepuppy_preview::PreviewRequestId,
        source: PreviewSource,
        check: codepuppy_preview::ReadCheck,
    ) -> Result<(), TaskSubmitError> {
        let read = move || -> Settle<WorkspaceScope> {
            let cancel = check.cancel().clone();
            let limit = check.read_limit();
            let read = match source(limit, &cancel) {
                Ok(None) => return Box::new(|_, _, _| None),
                Ok(Some(part)) => match check.check_part(part) {
                    Ok(None) => return Box::new(|_, _, _| None),
                    Ok(Some(checked)) => Ok(checked),
                    Err(error) => Err(error),
                },
                Err(error) => Err(error.into()),
            };
            if cancel.is_cancelled() {
                return Box::new(|_, _, _| None);
            }
            // Here as well, for a large text takes longer to read than a window may go undrawn.
            let text = read
                .as_ref()
                .ok()
                .filter(|checked| checked.is_markdown())
                .and_then(codepuppy_preview::CheckedRead::text);
            let page = text.map(|text| (Arc::clone(text), MarkdownFile::read(text)));
            if cancel.is_cancelled() {
                return Box::new(|_, _, _| None);
            }
            let ended = codepuppy_preview::Command::ReadEnded { window, request, read };
            Box::new(move |own, _, effects| {
                if let (Some(part), Some(page)) = (own.window(window), page) {
                    part.page = Some(page);
                }
                // The change of the account or the engine asked for its own read; this one is awaited by no
                // pane then.
                effects.raise(WorkspaceEffect::Preview(ended));
                None
            })
        };
        let lost = codepuppy_preview::Command::FetchFailed { window, request };
        self.submit(
            Job::on(LaneName::Files, read)
                .asked_in(window)
                .within(&[])
                .lost_untold()
                .if_lost(|_, _, effects| effects.look_again(WorkspaceEffect::Preview(lost))),
        )
    }

    /// Converts a verified document into its pages on the files lane. A pane that shows something
    /// else by then ignores what comes back, and the job itself stops early.
    fn convert_document(&mut self, job: codepuppy_preview::OfficeConversionJob) -> Result<(), TaskSubmitError> {
        let (window, request, source_digest) = (job.window, job.request, job.source_digest);
        let source = self.workspace.previews.service.document(&source_digest);
        let failed = codepuppy_preview::Command::OfficeFailed { window, request };
        let ended = failed.clone();
        let convert = move || -> Settle<WorkspaceScope> {
            let converted = source.and_then(|source| codepuppy_preview::convert_office(&job, &source).ok());
            let answer = converted.map_or(failed, |converted| codepuppy_preview::Command::OfficePagesArrived {
                window,
                request,
                source_digest,
                pages: converted.pages,
                advisories: converted.advisories,
                finished: true,
            });
            Box::new(move |_, _, effects| {
                effects.look_again(WorkspaceEffect::Preview(answer));
                None
            })
        };
        self.submit(
            Job::on(LaneName::Files, convert)
                .asked_in(window)
                .within(&[])
                .if_lost(|_, _, effects| effects.look_again(WorkspaceEffect::Preview(ended))),
        )
    }

    /// Decodes the pixels of a verified image on the files lane, as [`Self::convert_document`] does a
    /// document.
    fn decode_picture(&mut self, job: codepuppy_preview::PictureJob) -> Result<(), TaskSubmitError> {
        let window = job.window;
        let source = self.workspace.previews.service.document(&job.source_digest);
        let ended = picture_of(&job, None);
        let decode = move || -> Settle<WorkspaceScope> {
            let picture = source.and_then(|source| codepuppy_preview::decode_picture(&job, &source));
            let answer = picture_of(&job, picture);
            Box::new(move |_, _, effects| {
                effects.look_again(WorkspaceEffect::Preview(answer));
                None
            })
        };
        self.submit(
            Job::on(LaneName::Files, decode)
                .asked_in(window)
                .within(&[])
                .if_lost(|_, _, effects| effects.look_again(WorkspaceEffect::Preview(ended))),
        )
    }

    /// Has the slides of `job` drawn on their own lane, as [`Self::convert_document`] has a document converted.
    fn draw_slides(&mut self, job: codepuppy_preview::SlidesJob) -> Result<(), TaskSubmitError> {
        let window = job.window;
        let slides = self.workspace.previews.slides.clone();
        let ended = slides_of(&job, None);
        let draw = move || -> Settle<WorkspaceScope> {
            let answer = slides_of(&job, slides.and_then(|slides| slides.draw(&job)));
            Box::new(move |_, _, effects| {
                effects.look_again(WorkspaceEffect::Preview(answer));
                None
            })
        };
        self.submit(
            Job::on(LaneName::Slides, draw)
                .asked_in(window)
                .within(&[])
                .lost_untold()
                .if_lost(|_, _, effects| effects.look_again(WorkspaceEffect::Preview(ended))),
        )
    }

    fn apply_preview(
        &mut self,
        command: codepuppy_preview::Command,
    ) -> Result<codepuppy_preview::Outcome, codepuppy_preview::DomainError> {
        let (session, reports) = (self.conversation.snapshot(), &self.automation);
        let (granted, answers) = (self.workspace.previews.authority.as_ref(), &self.workspace.answers);
        let ports = MessageTexts { granted, session, reports, answers };
        self.workspace.previews.service.apply(command, &ports)
    }

    /// The text part of a message `resource` names, if the host holds it.
    pub(super) fn message_text(&self, resource: &PreviewResourceRef) -> Option<&str> {
        message_text(self.conversation.snapshot(), &self.automation, resource)
    }

    pub(super) fn workspace_page_props(&self, window: WindowId, state: &WindowState) -> feature_workspace::ViewProps {
        let (chat, part) = (state.chat.as_ref(), state.parts.workspace());
        // A window has the folder of its chat or the one it is just opening, and otherwise none.
        let opening = || state.opening.front().and_then(Opening::folder);
        let directory = chat.map(|chat| chat.directory.clone()).or_else(opening);
        let facts = chat.and_then(|chat| self.workspace.facts.get(&chat.workspace));
        let terminals = chat.map(|chat| self.workspace.terminals_of(window, &chat.workspace)).unwrap_or_default();
        let pane = self.workspace.previews.service.pane(window);
        let (terminals, locale) = (self.workspace.terminal_tabs(terminals), state.summary.locale);
        let sources = WorkspaceSources { facts, terminals, locale };
        let mut props = workspace_binding::page_props(directory.as_ref(), &part.view, sources, pane.as_ref());
        if let PreviewPaneState::Ready { body: PreviewBodyView::Text { text, laid, .. }, .. } = &mut props.preview.state
            && let Some((_, page)) = part.page.as_ref().filter(|(read, _)| Arc::ptr_eq(read, text))
        {
            *laid = TextLaid::Page(page.clone());
        }
        if let Some(view) = self.workspace.connector_view(window) {
            workspace_binding::show_connector_view(&mut props.preview, &view);
        }
        let shown = pane.as_ref().and_then(codepuppy_preview::PaneSnapshot::current);
        let given = shown.and_then(|shown| answers::given_in(self.conversation.snapshot(), &shown.resource));
        props.preview.given = given.map(|(_, facts)| facts.name);
        let shown = props.selected_terminal;
        props.terminal = shown.and_then(|lease| self.workspace.terminal_pane(lease, part.has_terminal_focus));
        props.typed.clone_from(&part.typed);
        props.width = state.columns.width(Column::Rail, state.is_in_chat()).max(0.0) as u16;
        props.has_chat = chat.is_some_and(|chat| chat.session.is_some());
        (props.turn, props.loose_comment) = (self.turn_state(window, state), self.loose_comment(window));
        if props.files_shown == FilesShown::Produced {
            (props.produced, props.tasks) = self.produced_state(state).unwrap_or_default();
        }
        props.folders = self.workspace.folders.choices(state.summary.locale);
        props.has_finder = codepuppy_platform::host_target() == codepuppy_platform::HostTarget::MacOs;
        if let Some(directory) = directory {
            let shown = self.workspace.shown_file(window, chat);
            let is_protected = |key: &DraftKey| {
                let files = facts.map(|facts| facts.files.as_slice()).unwrap_or_default();
                files.iter().any(|file| file.protected && file.path == key.path)
            };
            props.edit = match &shown {
                Some(key) if pane.as_ref().is_some_and(workspace_binding::shows_text) => {
                    if is_protected(key) {
                        FileEdit::Protected
                    } else {
                        FileEdit::Yes
                    }
                }
                _ => FileEdit::No,
            };
            let read = pane.as_ref().and_then(|pane| {
                let codepuppy_preview::PreviewStatus::Ready(ready) = &pane.status else { return None };
                let content = ready.content?;
                let is_part = matches!(&ready.body, codepuppy_preview::PreviewBody::Text { truncated: true, .. });
                Some(if is_part {
                    FileVersion::Stamp(RevisionToken::from_digest(content.file_revision?))
                } else {
                    FileVersion::Digest(RevisionToken::from_digest(content.digest))
                })
            });
            let left = self.workspace.service.left_in(&directory);
            self.workspace.service.with_work(window, |work| {
                workspace_binding::show_work(&mut props, &directory, work, left, shown.as_ref(), read);
            });
        }
        props
    }

    /// The page of the rail that `window` sees; `None` while the rail is closed.
    fn rail_page(&self, window: WindowId) -> Option<WorkspaceTab> {
        let state = self.windows.get(&window).filter(|state| state.shows(Surface::Workspace))?;
        let pane = self.workspace.previews.service.pane(window);
        let view = &state.parts.workspace().view;
        let rail = RailState {
            has_folder: state.chat.is_some(),
            has_review: state.chat.as_ref().is_some_and(|chat| chat.session.is_some())
                || view.review_shown == ReviewShown::All,
            has_preview: pane.is_some_and(|pane| pane.status != codepuppy_preview::PreviewStatus::Empty),
        };
        Some(rail.shown(view.tab))
    }

    /// Something hangs over the page of `window`, or does not any more: a native view would cover it.
    pub(super) fn cover_page(&mut self, window: WindowId, is_covered: bool) {
        let Some(state) = self.windows.get(&window) else { return };
        let parts = &state.parts;
        let is_asked = parts.shell().dialog().is_some() || parts.data_clear().question().is_some();
        let is_covered = is_covered || is_asked || parts.palette().query().is_some();
        if parts.workspace().is_covered == is_covered {
            return;
        }
        if let Some(part) = self.own::<WorkspaceScope>().window(window) {
            part.is_covered = is_covered;
        }
        self.follow_region(window);
    }

    /// Tells the preview pane of `window` whether the window draws the region of its native view now, not
    /// on another page, under a menu, nor while the file is edited in its place, and where that is.
    fn follow_region(&mut self, window: WindowId) {
        let is_there = self.rail_page(window) == Some(WorkspaceTab::Preview);
        if self.workspace.previews.service.page_is_shown(window) == Some(!is_there) {
            self.preview(codepuppy_preview::Command::ShowPage { window, shown: is_there }).ok();
        }
        let is_covered = self.windows.get(&window).is_none_or(|state| state.parts.workspace().is_covered);
        let is_on_page = is_there && !is_covered;
        let file = self.file_shown_in(window).filter(|_| is_on_page);
        let shown = is_on_page && !file.is_some_and(|file| self.workspace.is_edited(window, &file));
        let previews = &self.workspace.previews.service;
        if previews.shows_region(window) != shown && previews.pane(window).is_some() {
            self.preview(codepuppy_preview::Command::ShowRegion { window, shown }).ok();
        }
        let Some(state) = self.windows.get(&window).filter(|_| shown) else { return };
        let mode = state.summary.surface.mode();
        // What another entry of the pane had is gone with it, and the layout may have stayed the same.
        if let Some(bounds) =
            state.parts.workspace().region.filter(|bounds| self.workspace.previews.service.wants_place(window, *bounds))
        {
            self.preview(codepuppy_preview::Command::PlaceNative { window, mode, bounds }).ok();
        }
    }

    /// Whether the page beside the chat of `window` is on a file that is edited.
    pub(super) fn is_edited_beside(&self, window: WindowId) -> bool {
        let is_there = self.rail_page(window) == Some(WorkspaceTab::Preview);
        self.file_shown_in(window).filter(|_| is_there).is_some_and(|file| self.workspace.is_edited(window, &file))
    }

    /// Brings the native view of every window to what its preview pane says now. A view that could not be
    /// opened is tried again at the next poll.
    pub(super) fn follow_preview_views(&mut self) {
        let Some(views) = self.workspace.previews.views.clone() else { return };
        let has_views = self.workspace.previews.service.has_native_views();
        // The one that is gone is closed too.
        let mut ended = Vec::new();
        if std::mem::replace(&mut self.workspace.previews.had_views, has_views) || has_views {
            let panes = self.workspace.previews.service.snapshot();
            for (window, _) in views.follow_panes(&panes) {
                // A document no view opens for is read as text.
                let document = panes.panes.iter().find(|pane| pane.window == window).and_then(|pane| pane.laying_out);
                ended.extend(document.map(|document| (window, document, false)));
            }
        }
        for (window, source_digest, is_drawn) in ended.into_iter().chain(views.layouts_ended()) {
            self.preview(codepuppy_preview::Command::LayoutEnded { window, source_digest, is_drawn }).ok();
        }
    }

    /// The workspace page a press in `window` was made on. Rows that another window or a listing moved since are not
    /// the ones pressed. `None` before the page was ever drawn.
    fn pressed_page(&self, window: WindowId) -> Result<Option<feature_workspace::ViewProps>, HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        if !state.links_ready {
            // Without a first frame there is no drawn page: the call itself is about the live one.
            return Ok(Some(self.workspace_page_props(window, state)));
        }
        let Some(drawn) = state.pressed(|drawn| drawn.workspace.as_ref()) else { return Ok(None) };
        // Typed text is the window's alone, up to the last key.
        let typed = state.parts.workspace().typed.clone();
        Ok(Some(feature_workspace::ViewProps { typed, ..drawn.props.clone() }))
    }

    /// What somebody else wrote into `path`, which `window` edits, as far as the page says so.
    pub(super) fn written_outside(&self, window: WindowId, path: &str) -> Option<RevisionToken> {
        let directory = self.windows.get(&window)?.chat.as_ref()?.directory.clone();
        let file = DraftKey { directory, path: path.to_owned() };
        self.workspace.service.with_work(window, |work| work.drafts.get(&file)?.outside())
    }

    /// Where the file on `page`, which was pressed, is listed there. The row of a file is known by its name, so the
    /// press on it goes with the row to the frame that was drawn since and brings the place it has in that one.
    fn file_as_pressed(&self, window: WindowId, page: &feature_workspace::ViewProps, index: usize) -> Option<usize> {
        let drawn = self.windows.get(&window)?.presented.as_ref().and_then(|drawn| drawn.workspace.as_ref());
        let Some(drawn) = drawn else { return Some(index) };
        let (FilesState::Listed(since), FilesState::Listed(then)) = (&drawn.props.files, &page.files) else {
            return None;
        };
        let pressed = since.get(index)?;
        then.iter().position(|file| file.path == pressed.path)
    }

    /// The user took the folder `directory` for `window`. A new chat goes there with everything that is written in
    /// it.
    fn take_folder(&mut self, window: WindowId, workspace: WorkspaceId, directory: CanonicalDirectory) {
        self.own::<ConversationScope>().move_new_chat(window, &workspace);
        self.enter_chat(window, workspace, directory, None);
    }

    /// Switches `window` to a chat in `workspace`, which it is attached to: the session `session`
    /// (`None` is the new-chat slot). The workspace it leaves waits for it with its terminals and its
    /// page as they are, until the window closes it or is closed itself; the drafts it left behind stay
    /// with their own keys, and the preview pane follows the window into its new workspace.
    pub(super) fn enter_chat(
        &mut self,
        window: WindowId,
        workspace: WorkspaceId,
        directory: CanonicalDirectory,
        session: Option<SessionId>,
    ) {
        let Some(current) = self.windows.get(&window).map(|state| state.chat.clone()) else { return };
        if let Some(session) = &session {
            self.own::<SystemScope>().chat_is_in(window, session);
        }
        if current.as_ref().is_some_and(|chat| chat.workspace == workspace) {
            let is_left = current.as_ref().is_some_and(|chat| chat.session != session);
            if let Some(state) = self.windows.get_mut(&window) {
                state.chat = Some(ChatSlot { workspace, directory, session });
            }
            if is_left {
                // What was played beside the chat ends with it; its file is there again with the next poll.
                self.preview(codepuppy_preview::Command::ShowPage { window, shown: false }).ok();
            }
            self.own::<ConversationScope>().show_unsent(window);
            return;
        }
        let previewed = self.file_shown_in(window).map(|key| key.path);
        // A file that is edited keeps what was typed in it, for when the window is back in its folder.
        self.own::<WorkspaceScope>().type_for_page(window);
        self.workspace.service.last_folder_is(directory.clone());
        self.workspace.show_only(window, workspace.clone());
        let Some(state) = self.windows.get_mut(&window) else { return };
        let directory_entered = directory.clone();
        state.chat = Some(ChatSlot { workspace: workspace.clone(), directory, session });
        self.own::<ConversationScope>().show_unsent(window);
        // What was opened, selected and typed is of the folder it was done in, and is there again when
        // the window is.
        let mut own = self.own::<WorkspaceScope>();
        let Some((scope, part)) = own.both(window) else { return };
        let view = std::mem::take(&mut part.view);
        let was = view.clone();
        let page = scope.service.with_work(window, |work| {
            if let Some(left) = &current {
                let typed = std::mem::take(&mut part.typed);
                work.parked.insert(left.workspace.clone(), park_page(view, previewed, typed));
            }
            work.parked.remove(&workspace).unwrap_or_default()
        });
        part.was_begun = false;
        part.typed.clone_from(&page.typed);
        let previewed = page.previewed.clone();
        part.view = unpark_page(page, &was);
        self.take_early_pick(window);
        if let Some(left) = current.filter(|left| self.views_of(&left.workspace).next().is_none()) {
            // Whoever comes back looks at the folder as it is then.
            self.workspace.facts.remove(&left.workspace);
        }
        if self.server.is_reachable() {
            self.look_for_chats(window).ok();
        }
        // What the pane shows is authorised again in the workspace the window is in now; a file
        // of the one it left is blocked by the preview domain itself.
        let changed = codepuppy_preview::Command::WorkspaceChanged { window, workspace: Some(workspace.clone()) };
        self.preview(changed).ok();
        self.close_left_file(window, &workspace);
        self.open_in_engine(directory_entered);
        let is_shown = |path: &String| self.file_shown_in(window).is_some_and(|shown| shown.path == *path);
        if let Some(path) = previewed.filter(|path| !is_shown(path)) {
            self.open_file(window, workspace, path).ok();
        }
    }

    /// Has the engine that runs write in `folder`, where a window went, if it is a project of the user: at once, and
    /// before the next message there in any case.
    fn open_in_engine(&mut self, folder: CanonicalDirectory) {
        let Some(engine) = self.server.engine().cloned() else { return };
        let open = move || -> Settle<WorkspaceScope> {
            engine.folder_entered(&folder);
            nothing()
        };
        self.submit(Job::on(LaneName::Engine, open).within(&[]).lost_untold().draws_what_it_says()).ok();
    }

    /// The user goes to a chat of the folder `window` is in, which makes it a project of theirs whoever took the
    /// window there.
    pub(super) fn takes_folder(&mut self, window: WindowId) {
        if let Ok(ChatSlot { directory, .. }) = self.chat_of(window) {
            self.workspace.taken.insert(directory);
            self.open_taken_folders();
        }
    }

    /// Makes the folders the user went to projects of theirs. What the lane does not take is opened at the next look:
    /// until then whoever works there may write nothing without asking.
    pub(super) fn open_taken_folders(&mut self) {
        while let Some(directory) = self.workspace.taken.pop_first() {
            let (projects, folder) = (self.workspace.projects.clone(), directory.clone());
            let open = move || -> Settle<WorkspaceScope> {
                projects.open(&folder);
                Box::new(move |_, _, effects| {
                    effects.look_again(WorkspaceEffect::ProjectOpened(folder));
                    None
                })
            };
            if self.submit(folder_job(open).draws_what_it_says()).is_err() {
                self.workspace.taken.insert(directory);
                return;
            }
        }
    }

    /// Closes a file of another workspace than `workspace` in `window`: it has no tab in this one.
    fn close_left_file(&mut self, window: WindowId, workspace: &WorkspaceId) {
        let pane = self.workspace.previews.service.pane(window);
        let is_left = pane.as_ref().and_then(|pane| pane.current()).is_some_and(|shown| {
            matches!(&shown.resource, PreviewResourceRef::WorkspaceFile { workspace_id, .. } if workspace_id != workspace)
        });
        if is_left {
            self.preview(codepuppy_preview::Command::Close { window }).ok();
        }
    }

    fn chat_of(&self, window: WindowId) -> Result<ChatSlot, HostError> {
        self.windows.get(&window).and_then(|state| state.chat.clone()).ok_or(HostError::NoWorkspace)
    }

    /// Shows the page where another folder is chosen. The open one stays until that is found.
    fn show_folders(&mut self, window: WindowId) {
        self.switch_surface(window, Surface::Workspace);
        if self.chat_of(window).is_ok() {
            self.own::<WorkspaceScope>().typing(window, WindowWork::ask_for_folder);
        }
    }

    /// Opens the folder at `path`, typed or picked on the page. Until it is found, and when it is not, the
    /// window keeps what it shows and what was typed.
    fn open_directory(&mut self, window: WindowId, path: String) -> Result<(), HostError> {
        self.look_for_directory(window, path, None)
    }

    /// Opens the folder at `path`, chosen in a dialog. Whoever chose it from another page than the one of
    /// the folders goes on in a new chat in it.
    fn open_chosen(&mut self, window: WindowId, path: String) -> Result<(), HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let elsewhere = !state.shows(Surface::Workspace);
        self.look_for_directory(window, path, elsewhere.then_some(Surface::Conversation))
    }

    fn look_for_directory(&mut self, window: WindowId, typed: String, then: Option<Surface>) -> Result<(), HostError> {
        let (service, projects) = (Arc::clone(&self.workspace.service), self.workspace.projects.clone());
        let home = codepuppy_platform::user_home().ok();
        let path = typed_directory(&typed, home.as_deref()).map_err(DomainError::Identity)?;
        let make = self.workspace.folders.maker();
        let lookup = move || -> Settle<WorkspaceScope> {
            let found = make(&path).and_then(|()| attach_window(&service, &path, window));
            let found = opened(found, Some(&projects));
            Box::new(move |_, _, effects| {
                effects.look_again(WorkspaceEffect::DirectoryFound { window, found, then });
                None
            })
        };
        Ok(self.submit(folder_job(lookup).asked_in(window))?)
    }

    fn directory_found(
        &mut self,
        window: WindowId,
        found: FolderFound,
        then: Option<Surface>,
    ) -> Result<(), HostError> {
        let (workspace, directory) = found?;
        self.workspace.sync_roots();
        let Some(state) = self.windows.get(&window) else {
            // The window closed during the lookup, which attached it all the same.
            self.workspace.leave(window);
            return Ok(());
        };
        // Where there is no default folder new windows begin in the one chosen last.
        if self.workspace.folders.default_folder().is_none() {
            self.workspace.service.folder_chosen(directory.clone());
        }
        if then.is_some() || state.chat.as_ref().is_none_or(|chat| chat.workspace != workspace) {
            self.take_folder(window, workspace, directory);
        } else {
            // A link may have taken the window here before the user did.
            self.open_in_engine(directory);
            // The folder that was typed is the one the window is in.
            self.own::<WorkspaceScope>().type_for_page(window);
        }
        if let Some(surface) = then {
            self.switch_surface(window, surface);
        }
        Ok(())
    }

    /// Takes `window` out of its folder. It then has none, as before one was chosen, and shows nothing
    /// of the one it left; the terminals it opened there end.
    fn close_workspace(&mut self, window: WindowId) -> Result<(), HostError> {
        let chat = self.chat_of(window)?;
        let closed = chat.workspace.clone();
        let detach = WorkspaceCommand::Detach { workspace: chat.workspace, window };
        let outcome = self.workspace.service.handle(detach)?;
        self.workspace.forget_released(&outcome);
        self.workspace.drop_terminals(window, Some(&closed));
        self.workspace.sync_roots();
        if !outcome.closed.is_empty() {
            self.workspace.service.folder_closed(&chat.directory);
        }
        if !self.workspace.service.is_attached(&closed) {
            self.workspace.taken.remove(&chat.directory);
            self.workspace.projects.close(chat.directory);
        }
        // At once: an engine that starts before the next poll would still have the project open.
        self.store_folders();
        if let Some(state) = self.windows.get_mut(&window) {
            state.chat = None;
        }
        let mut own = self.own::<WorkspaceScope>();
        own.type_for_page(window);
        if let Some(part) = own.window(window) {
            part.view = WorkspaceWindow::default();
            part.typed.clear();
        }
        self.preview(codepuppy_preview::Command::WorkspaceChanged { window, workspace: None })?;
        self.preview(codepuppy_preview::Command::Close { window })?;
        if outcome.release_failures.is_empty() { Ok(()) } else { Err(DomainError::ReleaseFailed.into()) }
    }

    /// Reads the part of the folder that `window`'s tab shows again, off the frame.
    fn look_again(&mut self, window: WindowId) -> Result<(), HostError> {
        let (chat, look) = self.look_of(window)?;
        let folders = if let LookAt::Tree { folders, .. } = &look.at { Some(folders.clone()) } else { None };
        let workspace = chat.workspace.clone();
        self.submit(look_job(chat, look).asked_in(window))?;
        self.workspace.is_looked_at(&workspace, folders);
        Ok(())
    }

    fn look_of(&self, window: WindowId) -> Result<(ChatSlot, Look), HostError> {
        let chat = self.chat_of(window)?;
        let reviews_all = self
            .windows
            .get(&window)
            .is_some_and(|state| state.parts.workspace().view.review_shown == ReviewShown::All);
        let look = if reviews_all && self.rail_page(window) == Some(WorkspaceTab::Review) {
            self.look_at_changes(&chat.workspace)
        } else {
            self.look_at_tree(&chat.workspace)
        };
        Ok((chat, look))
    }

    /// Whether what `window` shows of `workspace` was looked for, whatever came of it.
    fn is_looked_for(&self, window: WindowId, workspace: &WorkspaceId) -> bool {
        let (Some(facts), Some(state)) = (self.workspace.facts.get(workspace), self.windows.get(&window)) else {
            return false;
        };
        let view = &state.parts.workspace().view;
        match self.rail_page(window) {
            Some(WorkspaceTab::Files) => facts.folders.contains_key(&view.folder),
            Some(WorkspaceTab::Review) => view.review_shown == ReviewShown::Turn || facts.is_git_asked,
            Some(WorkspaceTab::Terminal | WorkspaceTab::Preview) | None => true,
        }
    }

    /// One listing serves every window of the workspace, whatever folder each of them is in.
    fn look_at_tree(&self, workspace: &WorkspaceId) -> Look {
        let folders = self.views_of(workspace).flat_map(|view| ways_to(&view.folder)).collect();
        let protected = Arc::clone(self.approvals.protected());
        let limits = self.workspace.service.with_tree_limits(workspace, |limits| limits.clone()).unwrap_or_default();
        let at = LookAt::Tree { folders, limits, protected };
        Look { disk: self.workspace.disk.clone(), at }
    }

    /// The same for the diffs each window chose.
    fn look_at_changes(&self, workspace: &WorkspaceId) -> Look {
        let selected = self.views_of(workspace).filter_map(|view| view.selected_change.clone()).collect();
        Look { disk: self.workspace.disk.clone(), at: LookAt::Changes { selected } }
    }

    /// Looks at the files and the changes of `workspace` after something else than this desktop changed
    /// it, and reads the changed files again that a pane shows. Reports that come meanwhile make one more
    /// look afterwards.
    fn look_at_news(&mut self, workspace: &WorkspaceId, directory: CanonicalDirectory) {
        let Some(news) = self.workspace.service.take_folder_news(workspace) else { return };
        let looks = [self.look_at_tree(workspace), self.look_at_changes(workspace)];
        let (of, unseen) = (workspace.clone(), news.clone());
        let (seen, changed) = (workspace.clone(), news.clone());
        let read = move || -> Settle<WorkspaceScope> {
            let found = looks.map(|look| look.run(&directory));
            Box::new(move |own, _, effects| {
                own.service.folder_looked_at(&seen);
                // Nobody pressed for this look: the page alone says that it failed.
                found.into_iter().for_each(|found| drop(own.show_found(&seen, found)));
                let changed = ChangedFiles::Reported(changed);
                effects.look_again(WorkspaceEffect::FilesChanged { workspace: seen, changed });
                None
            })
        };
        let read = folder_job(read).if_lost(move |own, _, _| own.service.keep_folder_news(&of, unseen));
        if self.submit(read).is_err() {
            self.workspace.service.keep_folder_news(workspace, news);
        }
    }

    /// The page state of every window in `workspace`.
    fn views_of(&self, workspace: &WorkspaceId) -> impl Iterator<Item = &WorkspaceWindow> {
        let shares = move |state: &&WindowState| state.chat.as_ref().is_some_and(|chat| chat.workspace == *workspace);
        self.windows.values().filter(shares).map(|state| &state.parts.workspace().view)
    }

    /// Reads the folder `window` lists again, which could not be read.
    fn read_folder_again(&mut self, window: WindowId) -> Result<(), HostError> {
        let workspace = self.chat_of(window)?.workspace;
        let folder = self.own::<WorkspaceScope>().view(window)?.folder.clone();
        if let Some(facts) = self.workspace.facts.get_mut(&workspace) {
            facts.folders.remove(&folder);
        }
        self.look_again(window)
    }

    /// Lists the next batch of `folder`.
    fn load_more_files(&mut self, window: WindowId, folder: String) -> Result<(), HostError> {
        let workspace = self.chat_of(window)?.workspace;
        let listed = self.workspace.facts.get(&workspace).map_or(0, |facts| facts.files.len());
        self.workspace.service.with_tree_limits(&workspace, |limits| limits.ask_more(folder, listed))?;
        self.look_again(window)
    }

    /// Opens, stages or puts back one changed file, the one that was `seen`. The list and the diff are read
    /// again afterwards, whether or not git agreed.
    fn change_file(
        &mut self,
        window: WindowId,
        path: String,
        seen: Option<RevisionToken>,
        action: ChangeAction,
    ) -> Result<(), HostError> {
        let chat = self.chat_of(window)?;
        self.own::<WorkspaceScope>().view(window)?.selected_change = Some(path.clone());
        let look = self.look_at_changes(&chat.workspace);
        if action == ChangeAction::Open {
            let shown = self.workspace.facts.get(&chat.workspace);
            let deleted = shown.is_some_and(|facts| {
                let is_deleted = |change: &feature_workspace::ChangedFileView| {
                    change.path == path && change.kind == feature_workspace::ChangeKind::Deleted
                };
                facts.changes.listed().iter().any(is_deleted)
            });
            // Only the diff can show a file that is not there any more. The page of the changes stays: the
            // diff is on it, and the file under a tab of its own.
            if !deleted {
                self.open_file(window, chat.workspace.clone(), path)?;
            }
            return Ok(self.submit(look_job(chat, look).asked_in(window))?);
        }
        let git = Arc::clone(&self.workspace.disk.git);
        let change = move || -> Settle<WorkspaceScope> {
            let done = match action {
                ChangeAction::Stage | ChangeAction::Open => git.stage(&chat.directory, &path, seen.as_ref()),
                ChangeAction::Revert => git.revert(&chat.directory, &path, seen.as_ref()),
            };
            let found = look.run(&chat.directory);
            Box::new(move |own, _, effects| {
                let shown = own.show_found(&chat.workspace, found);
                if done.is_ok() && action == ChangeAction::Revert {
                    let changed = ChangedFiles::One(path);
                    effects.look_again(WorkspaceEffect::FilesChanged { workspace: chat.workspace, changed });
                }
                done.err().map(|error| DomainError::from(error).into()).or(shown)
            })
        };
        Ok(self.submit(folder_job(change).asked_in(window))?)
    }

    fn open_file(
        &mut self,
        window: WindowId,
        workspace_id: WorkspaceId,
        relative_path: String,
    ) -> Result<(), HostError> {
        let resource = PreviewResourceRef::WorkspaceFile { workspace_id, relative_path };
        self.preview(codepuppy_preview::Command::Open { window, resource }).map(drop)
    }

    /// Opens a file of the folder on the page of the rail that shows it.
    fn show_file(&mut self, window: WindowId, workspace_id: WorkspaceId, path: String) -> Result<(), HostError> {
        self.show_preview(window, PreviewResourceRef::WorkspaceFile { workspace_id, relative_path: path })
    }

    /// Opens `resource` on the page of the rail that shows it, wherever the window is now.
    pub(super) fn show_preview(&mut self, window: WindowId, resource: PreviewResourceRef) -> Result<(), HostError> {
        let resource = self.own::<WorkspaceScope>().own_view(window, resource);
        self.preview(codepuppy_preview::Command::Open { window, resource })?;
        self.show_preview_page(window)
    }

    /// Goes to the page of the rail that shows what the preview of `window` is on.
    fn show_preview_page(&mut self, window: WindowId) -> Result<(), HostError> {
        self.own::<WorkspaceScope>().view(window)?.tab = WorkspaceTab::Preview;
        self.follow_region(window);
        Ok(())
    }

    /// Closes the file that is open; its tab goes with it.
    pub(super) fn close_preview(&mut self, window: WindowId) -> Result<(), HostError> {
        let mut own = self.own::<WorkspaceScope>();
        // What was typed in it stays in its draft.
        own.type_for_page(window);
        let view = own.view(window)?;
        if view.tab == WorkspaceTab::Preview {
            view.tab = WorkspaceTab::Files;
        }
        self.preview(codepuppy_preview::Command::Close { window }).map(drop)
    }

    /// Reads the files of `workspace` that `changed` names again in every pane that shows one.
    fn read_files_again(&mut self, workspace: &WorkspaceId, changed: impl Fn(&str) -> bool) {
        for window in self.windows.ids() {
            let shown = self.workspace.previews.service.pane(window);
            let shown = shown.as_ref().and_then(|pane| pane.current()).map(|shown| &shown.resource);
            if let Some(PreviewResourceRef::WorkspaceFile { workspace_id, relative_path }) = shown
                && workspace_id == workspace
                && changed(relative_path)
            {
                self.open_file(window, workspace.clone(), relative_path.clone()).ok();
            }
        }
    }

    // ── editing ──────────────────────────────────────────────────────────────────────────────

    /// Starts to edit `path` in `window`, or goes on where the window left it.
    fn edit_file(&mut self, window: WindowId, path: String) -> Result<(), HostError> {
        if self.own::<WorkspaceScope>().change_draft(window, path.clone(), |_| ()).is_ok() {
            return Ok(());
        }
        let key = self.own::<WorkspaceScope>().draft_key(window, path)?;
        if self.file_shown_in(window).ok_or(NOTHING_TO_EDIT)? != key {
            return Ok(());
        }
        let (disk, protected) = (self.workspace.disk.clone(), Arc::clone(self.approvals.protected()));
        let read = move || -> Settle<WorkspaceScope> {
            let draft = disk.open(&key, &closes(&protected));
            Box::new(move |own, _, _| match draft {
                Ok(draft) => {
                    own.draft_opened(window, &key, draft);
                    None
                }
                Err(refused) => Some(DomainError::from(refused).into()),
            })
        };
        Ok(self.submit(folder_job(read).asked_in(window))?)
    }

    /// Saves the edited file `path`, then looks at what git says about it. The edit ends with it, unless
    /// more was typed meanwhile or it is not in the file; `knowingly` writes over what somebody else wrote
    /// there and the user has seen.
    fn save_file(&mut self, window: WindowId, path: String, knowingly: bool) -> Result<(), HostError> {
        let key = self.own::<WorkspaceScope>().draft_key(window, path)?;
        let chat = self.chat_of(window)?;
        let mut own = self.own::<WorkspaceScope>();
        let (scope, part) = own.both(window).ok_or(HostError::UnknownWindow)?;
        let save = scope.service.with_work(window, |work| work.start_save(&key, knowingly));
        let Some(save) = save else { return Ok(()) };
        // The diff of what was saved is the one that is looked for next.
        part.view.selected_change = Some(key.path.clone());
        let look = self.look_at_changes(&chat.workspace);
        let (disk, protected) = (self.workspace.disk.clone(), Arc::clone(self.approvals.protected()));
        let (of, sent) = (chat.workspace.clone(), save.clone());
        let write = move || -> Settle<WorkspaceScope> {
            let outcome = disk.save(&save, &closes(&protected));
            let found = look.run(&chat.directory);
            Box::new(move |own, _, effects| {
                let shown = own.show_found(&chat.workspace, found);
                own.save_settled(window, chat.workspace, save, outcome, effects).or(shown)
            })
        };
        // The worker ended with it: it may have written the file before.
        let write = folder_job(write).asked_in(window).if_lost(move |own, _, effects| {
            own.save_settled(window, of, sent, SaveOutcome::Unconfirmed, effects);
        });
        let unsent = key.clone();
        let write = write.if_not_begun(move |own, _, _| own.service.save_not_sent(window, &unsent));
        let submitted = self.submit(write);
        if submitted.is_err() {
            self.workspace.service.save_not_sent(window, &key);
        }
        Ok(submitted?)
    }

    /// Gives the edit of `path` up, and shows what the file holds now when the preview is still on it.
    fn discard_file(&mut self, window: WindowId, path: String) -> Result<(), HostError> {
        let key = self.own::<WorkspaceScope>().draft_key(window, path)?;
        let Some(Some(error)) = self.own::<WorkspaceScope>().typing(window, |work, typed| work.discard(&key, typed))
        else {
            return Ok(());
        };
        if self.file_shown_in(window).as_ref() != Some(&key) {
            return Ok(());
        }
        let gone = self.workspace.previews.service.pane(window).is_some_and(|pane| {
            pane.status == codepuppy_preview::PreviewStatus::Failed(codepuppy_preview::PreviewFailure::Gone)
        });
        if error == Some(FileError::Gone) || gone {
            return self.close_preview(window);
        }
        let workspace = self.chat_of(window)?.workspace;
        self.open_file(window, workspace, key.path)
    }

    /// Has what the terminals wrote since drawn and looks at the folder of every window that shows the
    /// workspace page for the first time.
    pub(super) fn poll_workspaces(&mut self) {
        for window in self.windows.ids() {
            self.own::<WorkspaceScope>().follow_preview(window);
            self.follow_region(window);
            let shown = self.windows.get(&window).filter(|state| state.shows(Surface::Workspace));
            let Some(ChatSlot { workspace, directory, .. }) = shown.and_then(|state| state.chat.clone()) else {
                continue;
            };
            if self.is_looked_for(window, &workspace) {
                self.look_at_news(&workspace, directory);
                continue;
            }
            // Asked for once: a folder that cannot be read is not read again on every frame. One the lane has
            // no room for is asked for again with the next poll.
            self.look_again(window).ok();
        }
        self.poll_terminals();
        self.poll_chat_reads();
    }
}

/// `view` as a window leaves it, with the file its preview was on and what it had `typed`.
fn park_page(view: WorkspaceWindow, previewed: Option<String>, typed: String) -> ParkedPage {
    let WorkspaceWindow {
        tab: _,
        review_shown: _,
        files_shown: _,
        produced_scope: _,
        source_of: _,
        folder,
        selected_change,
        selected_terminal,
    } = view;
    ParkedPage { folder, selected_change, selected_terminal, previewed, typed }
}

/// `page` as the window finds it again. Which pages of the rail it is on is the window's own, whatever
/// folder it is in; `was` is how it was in the last one.
fn unpark_page(page: ParkedPage, was: &WorkspaceWindow) -> WorkspaceWindow {
    WorkspaceWindow {
        tab: was.tab,
        review_shown: was.review_shown,
        files_shown: was.files_shown,
        produced_scope: was.produced_scope,
        source_of: None,
        folder: page.folder,
        selected_change: page.selected_change,
        selected_terminal: page.selected_terminal,
    }
}

/// What becomes of `job`: its pixels, or that there are none.
fn picture_of(
    job: &codepuppy_preview::PictureJob,
    picture: Option<codepuppy_preview::Picture>,
) -> codepuppy_preview::Command {
    let (window, request, source_digest) = (job.window, job.request, job.source_digest);
    codepuppy_preview::Command::PictureDecoded { window, request, source_digest, picture }
}

/// What becomes of `job`: the pages that were drawn, or that there are none.
const fn slides_of(
    job: &codepuppy_preview::SlidesJob,
    pages: Option<codepuppy_preview::DrawnSlides>,
) -> codepuppy_preview::Command {
    codepuppy_preview::Command::SlidesDrawn { window: job.window, request: job.request, pages }
}

/// The text part of a message `resource` names, as the timeline of a session has it or as it was
/// read for a run's report.
fn message_text<'a>(
    session: &'a codepuppy_session::Snapshot,
    reports: &'a AutomationScope,
    resource: &PreviewResourceRef,
) -> Option<&'a str> {
    if let Some(text) = reports.report(resource) {
        return Some(text);
    }
    let PreviewResourceRef::RichBlock { message_id, part_id } = resource else { return None };
    let mut messages = session.timelines.values().flat_map(|timeline| timeline.messages());
    let message = messages.find(|message| message.id == *message_id)?;
    match &message.parts.iter().find(|part| part.id == *part_id)?.content {
        codepuppy_session::timeline::PartContent::Text(part) => Some(&part.text),
        _ => None,
    }
}

/// What the host's authority grants and, besides, the texts the host holds: those of messages, of which the
/// report of an automation run is one, and the blocks of answers that are open. Its digest is taken from the very
/// text that is then read.
struct MessageTexts<'a> {
    granted: &'a dyn codepuppy_preview::Ports,
    session: &'a codepuppy_session::Snapshot,
    reports: &'a AutomationScope,
    answers: &'a codepuppy_preview::AnswerBlocks,
}

impl codepuppy_preview::Ports for MessageTexts<'_> {
    fn authorise(
        &self,
        resource: &PreviewResourceRef,
        fence: &EpochFence,
    ) -> Result<codepuppy_preview::AuthorisedResource, codepuppy_preview::DomainError> {
        self.granted.authorise(resource, fence).or_else(|refused| {
            if let PreviewResourceRef::McpAppView { view_id } = resource {
                let plan = codepuppy_preview::ReadPlan::McpApp { view_id: view_id.clone() };
                let granted = codepuppy_preview::AuthorisedResource { fence: fence.clone(), location: None, plan };
                return has_view(self.session, view_id).then_some(granted).ok_or(refused);
            }
            if let Some((_, facts)) = answers::given_in(self.session, resource) {
                let plan = codepuppy_preview::ReadPlan::Bytes { facts, integrity: Default::default() };
                return Ok(codepuppy_preview::AuthorisedResource { fence: fence.clone(), location: None, plan });
            }
            let markdown = || codepuppy_preview::ContentFacts {
                claimed_media_type: Some(String::from("text/markdown")),
                ..Default::default()
            };
            let message = || Some((markdown(), message_text(self.session, self.reports, resource)?.to_owned()));
            let (facts, text) = self.answers.text_of(resource).or_else(message).ok_or(refused)?;
            Ok(codepuppy_preview::AuthorisedResource {
                fence: fence.clone(),
                location: None,
                plan: codepuppy_preview::ReadPlan::Bytes {
                    facts,
                    integrity: codepuppy_preview::ExpectedIntegrity {
                        total_bytes: Some(text.len() as u64),
                        final_digest: Some(codepuppy_platform::crypto::sha256(text.as_bytes())),
                        chunk_digests: Vec::new(),
                    },
                },
            })
        })
    }
}

/// Why no shell runs in `folder`: a folder that is gone or closed to the user has to be seen to first,
/// anything else can be tried again. Looks at the disk.
fn terminal_not_started(folder: &Path, error: PtyError) -> DomainError {
    let unusable = |failure| DomainError::Identity(IdentityError::Unresolvable(failure));
    match error {
        PtyError::Spawn(ErrorKind::PermissionDenied) => unusable(StorageFailure::PermissionDenied),
        // It says the same of a shell that is missing.
        PtyError::Spawn(ErrorKind::NotFound) if directory_identity(folder).is_err() => {
            unusable(StorageFailure::NotAFile)
        }
        _ => DomainError::TerminalNotStarted,
    }
}

/// Attaches `window` to the workspace of `directory` on the managed server. The folder is looked up
/// on the calling thread.
fn attach_window(service: &DesktopWorkspaces, directory: &str, window: WindowId) -> FolderFound {
    let directory = directory.to_owned();
    let command = WorkspaceCommand::Attach { owner: ServerOwner::Managed, endpoint: None, directory, window };
    let attached = service.handle(command)?.attached.ok_or(HostError::NoWorkspace)?;
    Ok((attached.workspace, attached.directory))
}

/// Of a folder that was `found` where the user themselves went, `projects` are told before the window is there: it
/// is one of theirs now, and open to whatever the window sends next.
fn opened(found: FolderFound, projects: Option<&UserProjects>) -> FolderFound {
    if let (Ok((_, folder)), Some(projects)) = (&found, projects) {
        projects.open(folder);
    }
    found
}

impl Opening {
    /// Whether the user themselves goes there.
    const fn is_by_user(&self) -> bool {
        match self {
            Self::Folder { by_user, .. } | Self::Link { by_user, .. } => *by_user,
            Self::File { .. } => true,
            Self::Question { .. } => false,
        }
    }

    /// The folder that has to be looked up before this can be opened.
    pub(super) fn folder(&self) -> Option<CanonicalDirectory> {
        match self {
            Self::Folder { directory: folder, .. } | Self::File { folder, .. } | Self::Question { folder, .. } => {
                Some(folder.clone())
            }
            Self::Link { route: DeepLinkRoute::OpenChat { directory, .. }, .. } => {
                CanonicalDirectory::new(directory.as_deref()?).ok()
            }
            Self::Link { .. } => None,
        }
    }
}

impl DesktopHost {
    /// The open workspaces and the windows attached to each.
    pub fn workspaces_snapshot(&self) -> WorkspaceSnapshot {
        self.core.borrow().workspace.service.snapshot()
    }

    /// Opens `resource` in `window`'s preview pane; the preview domain re-authorises it first.
    pub fn open_preview(&self, window: WindowId, resource: PreviewResourceRef) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        core.show_preview(window, resource)?;
        core.switch_surface(window, Surface::Workspace);
        Ok(())
    }

    /// Applies a preview command from an adapter (read chunks, native placement, overlays).
    pub fn preview_command(
        &self,
        command: codepuppy_preview::Command,
    ) -> Result<codepuppy_preview::Outcome, HostError> {
        self.core.borrow_mut().preview(command)
    }

    pub fn preview_pane(&self, window: WindowId) -> Option<codepuppy_preview::PaneSnapshot> {
        self.core.borrow().workspace.previews.service.pane(window)
    }

    /// The verified bytes with `digest` that some window's pane shows now, for the web view or converter
    /// that draws them; `None` as soon as no pane does.
    pub fn preview_document(&self, digest: &codepuppy_contracts::primitives::Sha256Digest) -> Option<Arc<[u8]>> {
        self.core.borrow().workspace.previews.service.document(digest)
    }

    /// The same documents for the backend that serves them to web views from a thread of its own. What a
    /// pane does not show any more, such as after its access was withdrawn, is not served either.
    pub fn preview_documents(&self) -> Arc<dyn PreviewDocumentSource> {
        Arc::new(self.core.borrow().workspace.previews.service.documents())
    }

    /// Brings the native view of every window to what its preview pane says now: placed, hidden, shown
    /// again or gone. Called after every poll by who holds `surfaces`; `binding` names the proxy of an
    /// MCP application. Returns the views that could not be shown.
    pub fn follow_previews<B: NativeWebViewBackend>(
        &self,
        surfaces: &PreviewSurfaces<B>,
        binding: impl Fn(&McpAppViewId) -> Option<McpAppBinding>,
    ) -> Vec<(WindowId, WebSurfaceError)> {
        let panes = self.core.borrow().workspace.previews.service.snapshot();
        surfaces.follow_panes(&panes, binding)
    }

    /// The layout of `window` has `bounds` for the native view of its preview.
    pub fn place_preview(&self, window: WindowId, bounds: codepuppy_preview::NativeBounds) {
        let mut core = self.core.borrow_mut();
        if let Some(part) = core.own::<WorkspaceScope>().window(window) {
            part.region = Some(bounds);
        }
        core.follow_region(window);
    }

    /// Preview effects (reads to start or cancel, native views to show or hide) since the last take.
    pub fn take_preview_effects(&self) -> Vec<codepuppy_preview::Effect> {
        std::mem::take(&mut self.core.borrow_mut().workspace.previews.effects)
    }

    /// A press on the workspace page as `window` drew it. A page of a folder the window has left asks
    /// for nothing in the one it is in: only its tab is the window's own.
    pub fn workspace_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let pressed = self.core.borrow().pressed_page(window)?;
        let Some(page) = pressed else { return Ok(()) };
        let intent = match intent {
            UiIntent::Choose { listbox: feature_workspace::FILES_KEY, index } => {
                match self.core.borrow().file_as_pressed(window, &page, index) {
                    Some(index) => UiIntent::Choose { listbox: feature_workspace::FILES_KEY, index },
                    None => return Ok(()),
                }
            }
            intent => intent,
        };
        match feature_workspace::intent_action(&page, intent) {
            Some(action) if self.accepts(window, action.depends_on()) => self.workspace_action(window, action),
            _ => Ok(()),
        }
    }

    /// Forwards a workspace page action: tabs and selections stay in the window, a diff or file
    /// opens in the preview pane, terminals are leases of the workspace.
    pub fn workspace_action(&self, window: WindowId, action: WorkspaceAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let mut own = core.own::<WorkspaceScope>();
        let view = own.view(window)?;
        match action {
            WorkspaceAction::ChooseDirectory => core.ask_for_folder(window),
            WorkspaceAction::SwitchDirectory => core.show_folders(window),
            WorkspaceAction::OpenDirectory { path } => core.open_directory(window, path)?,
            WorkspaceAction::KeepDirectory => own.type_for_page(window),
            WorkspaceAction::CloseWorkspace => core.close_workspace(window)?,
            WorkspaceAction::SelectTab(tab) => {
                view.tab = tab;
                // The folder may have changed since it was looked at; without one there is nothing to look at.
                let looks = matches!(tab, WorkspaceTab::Files | WorkspaceTab::Review);
                if looks && core.chat_of(window).is_ok() {
                    core.look_again(window)?;
                    core.own::<WorkspaceScope>().look_at_made(window);
                }
            }
            WorkspaceAction::ShowReview(shown) => {
                (view.tab, view.review_shown) = (WorkspaceTab::Review, shown);
                core.look_again(window)?;
            }
            WorkspaceAction::ShowFiles(shown) => {
                view.files_shown = shown;
                own.look_at_made(window);
            }
            WorkspaceAction::ShowProduced(scope) => {
                view.produced_scope = scope;
                own.look_at_made(window);
            }
            WorkspaceAction::FetchRun { run } => core.fetch_run(window, &run)?,
            WorkspaceAction::ReadProduced => own.read_produced_again(window)?,
            WorkspaceAction::ShowFolder { path } => {
                view.folder = path;
                core.look_again(window)?;
            }
            WorkspaceAction::ReadFolder => core.read_folder_again(window)?,
            WorkspaceAction::LoadMoreFiles { folder } => core.load_more_files(window, folder)?,
            WorkspaceAction::OpenFile { path } => {
                let workspace = core.chat_of(window)?.workspace;
                core.show_file(window, workspace, path)?;
            }
            WorkspaceAction::Change { path, seen, action } => core.change_file(window, path, seen, action)?,
            WorkspaceAction::Review(action) => core.act_on_review(window, action)?,
            WorkspaceAction::OpenWith { path } => core.open_with(window, path)?,
            WorkspaceAction::QuickLook { path } => core.look_at_file(window, path)?,
            WorkspaceAction::RevealFile { path } => core.reveal_file(window, path)?,
            WorkspaceAction::SaveCopy { path } => core.save_copy(window, path)?,
            WorkspaceAction::EditFile { path } => core.edit_file(window, path)?,
            WorkspaceAction::EditLine { path, index } => own.change_draft(window, path, |draft| draft.select(index))?,
            WorkspaceAction::ListLines { path, from } => {
                own.change_draft(window, path, |draft| draft.list_from(from))?
            }
            WorkspaceAction::InsertLine { path } => own.change_draft(window, path, FileDraft::insert_below)?,
            WorkspaceAction::RemoveLine { path } => own.change_draft(window, path, FileDraft::remove_line)?,
            WorkspaceAction::SaveFile { path } => core.save_file(window, path, false)?,
            WorkspaceAction::OverwriteFile { path } => core.save_file(window, path, true)?,
            WorkspaceAction::DiscardFile { path } => core.discard_file(window, path)?,
            WorkspaceAction::SelectTerminal { lease } => {
                view.selected_terminal = Some(lease);
            }
            WorkspaceAction::NewTerminal => core.new_terminal(window)?,
            WorkspaceAction::CloseTerminal { lease } => core.own::<WorkspaceScope>().close_terminal(window, &lease)?,
            // Its lane shows what became of it.
            WorkspaceAction::ActOnTerminal { lease, act } => return core.act_on_terminal(window, &lease, act),
            WorkspaceAction::ClosePreview => core.close_preview(window)?,
            WorkspaceAction::KnowViewBlocked => core.workspace.know_view_blocked(window),
            WorkspaceAction::PreviewBack => {
                core.preview(codepuppy_preview::Command::Back { window })?;
            }
            WorkspaceAction::PreviewForward => {
                core.preview(codepuppy_preview::Command::Forward { window })?;
            }
            WorkspaceAction::Zoom(step) => core.zoom_preview(window, step)?,
            WorkspaceAction::CopyImage => core.copy_image(window)?,
            WorkspaceAction::ShowSource(shows) => {
                let shown = core.workspace.shown_resource(window).filter(|_| shows);
                core.own::<WorkspaceScope>().view(window)?.source_of = shown;
            }
            WorkspaceAction::OpenLink(link) => core.follow_link_of_file(window, &link)?,
            WorkspaceAction::SaveTable { text, number } => core.save_answer_table(window, &text, number)?,
        }
        core.kernel.redraw();
        Ok(())
    }

    /// The engine that watches the folder of `change` reported it. Its page looks again with the next
    /// poll that shows it. `false` when it is no news to any window.
    pub fn folder_changed(&self, change: &FolderChange) -> bool {
        self.core.borrow().workspace.service.folder_changed(change)
    }

    /// The folders whose engine is to be told now that a window has them open, so that it does not take
    /// them for idle. Asked again and again; each folder is named when its turn comes.
    pub fn viewed_folders_due(&self) -> Vec<CanonicalDirectory> {
        let core = self.core.borrow();
        core.workspace.service.viewed_folders_due(now_ms(core.kernel.clock.as_ref()))
    }

    /// What the engine adapter reported about a workspace's files and changes.
    pub fn report_workspace(&self, workspace: WorkspaceId, facts: WorkspaceFacts) {
        let mut core = self.core.borrow_mut();
        core.kernel.redraw();
        core.workspace.facts.insert(workspace, facts);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::ffi::OsString;
    use std::io::Read;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Instant;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::ports::ManualClock;
    use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, UtcTimestamp};
    use codepuppy_platform::{ManagedChild, ProcessSpec, PtyOutputChunk};
    use codepuppy_preview::ShownView;
    use codepuppy_ui::Message;
    use codepuppy_ui::host::{Ime, Mods, Runtime};
    use codepuppy_workspace::{
        FOLDER_ENTRIES, FileFailure, FileReplacePort, FolderFilesPort, GitError, KeptAs, KeptVersion, TREE_ROWS,
        TreeRow, TreeRowKind,
    };
    use feature_workspace::{FOLDER_INPUT_KEY, IntegrityBadge, PreviewBodyView, PreviewPaneState};

    use super::*;

    /// Terminals that run nothing; `ends` is how each release goes and `left` what a shutdown leaves.
    struct Terminals {
        ends: Result<(), PtyError>,
        left: usize,
        released: Mutex<Vec<PtySessionHandle>>,
        /// Whether a program starts when one is opened.
        starts: AtomicBool,
        /// The data root of the host lies here and goes with it.
        _data: Folder,
    }

    impl PtySupervisor for Terminals {
        fn open(&self, lease: &ResourceLease, _: &PtySessionSpec) -> Result<PtySessionHandle, PtyError> {
            if self.starts.load(Ordering::SeqCst) { Ok(lease.into()) } else { Err(PtyError::UnknownSession) }
        }

        fn write(&self, _: PtySessionHandle, _: &[u8]) -> Result<(), PtyError> {
            Err(PtyError::UnknownSession)
        }

        fn resize(&self, _: PtySessionHandle, _: PtySize) -> Result<(), PtyError> {
            Err(PtyError::UnknownSession)
        }

        fn take_output(&self, _: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError> {
            Err(PtyError::UnknownSession)
        }

        fn release(&self, session: PtySessionHandle, grace: Duration) -> Result<(), PtyError> {
            assert!(!grace.is_zero(), "what runs in a terminal may end by itself");
            self.released.lock().unwrap().push(session);
            self.ends
        }

        fn shutdown(&self, _: Instant) -> usize {
            self.left
        }
    }

    /// A host with a workspace and `terminals`.
    fn host(ends: Result<(), PtyError>, left: usize) -> (DesktopHost, Arc<Terminals>) {
        let data = Folder::new("terminals-data", &[]);
        let root = data.0.join("root");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let (released, starts) = (Mutex::default(), AtomicBool::new(false));
        let terminals = Arc::new(Terminals { ends, left, released, starts, _data: data });
        let mut environment = HostEnvironment::system(|_| None);
        environment.pty = Some(terminals.clone());
        let config = crate::bootstrap::launch_config(Some(Path::new("/tmp/cp-terminals-workspace"))).unwrap();
        (composition.desktop_host(config, environment), terminals)
    }

    /// The page of `window` has room for a terminal, which nothing here draws.
    pub(super) fn has_room(host: &DesktopHost, window: WindowId) {
        let act = codepuppy_ui::TerminalAct::Fits { columns: 80, rows: 24 };
        host.terminal_act(window, UiIntent::Terminal { terminal: feature_workspace::TERMINAL_SCREEN_KEY, act });
    }

    /// A window with one new terminal.
    fn terminal(host: &DesktopHost) -> (WindowId, ResourceLease) {
        let window = host.open_window(Surface::Workspace).window();
        has_room(host, window);
        host.workspace_action(window, WorkspaceAction::NewTerminal).unwrap();
        (window, host.window_leases(window).remove(0))
    }

    #[test]
    fn a_terminal_ends_with_its_lease_when_it_or_its_window_closes() {
        // `UnknownSession`: nothing ever ran under the lease, which is no failure of the close.
        for ends in [Ok(()), Err(PtyError::UnknownSession)] {
            let (host, terminals) = host(ends, 0);
            let ((first, one), (second, two)) = (terminal(&host), terminal(&host));
            assert!(terminals.released.lock().unwrap().is_empty());

            host.workspace_action(first, WorkspaceAction::CloseTerminal { lease: one.clone() }).unwrap();
            assert_eq!(*terminals.released.lock().unwrap(), [PtySessionHandle::from(&one)]);
            host.close_window(second);
            assert_eq!(*terminals.released.lock().unwrap(), [&one, &two].map(PtySessionHandle::from));
        }
    }

    #[test]
    fn a_terminal_that_could_not_be_ended_is_reported_when_it_closes_and_when_the_host_does() {
        let (host, _terminals) = host(Err(PtyError::Io(std::io::ErrorKind::Other)), 1);
        let (window, lease) = terminal(&host);
        let closed = host.workspace_action(window, WorkspaceAction::CloseTerminal { lease });
        assert_eq!(closed, Err(HostError::Workspace(codepuppy_workspace::DomainError::ReleaseFailed)));
        assert!(host.window_leases(window).is_empty());
        assert_eq!(host.shutdown(Duration::from_secs(5)).owned_children_remaining, 1);
    }

    // ── a real folder, git and terminals behind the rendered page ─────────────────────────────

    const LONG: Duration = Duration::from_secs(20);

    /// What a system tool printed once it ended.
    fn run_tool(program: &str, args: &[&str], folder: &Path) -> String {
        let spec = args.iter().fold(ProcessSpec::new(program, folder), |spec, arg| spec.arg(*arg));
        let mut child = ManagedChild::spawn(&spec.inherit_env(&["PATH", "HOME"])).unwrap();
        let mut printed = String::new();
        child.take_stdout().unwrap().read_to_string(&mut printed).unwrap();
        printed
    }

    /// A real folder, removed on drop. Only adapters touch files, so the system's own tools do it here.
    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str, files: &[(&str, &str)]) -> Self {
            let make = "cd \"$(mktemp -d \"./cp-workspace-$1.XXXXXX\")\" && pwd -P";
            let path = run_tool("/bin/sh", &["-c", make, "sh", tag], &std::env::temp_dir());
            let folder = Self(PathBuf::from(path.trim_end()));
            assert!(folder.0.is_absolute(), "no folder was made for {tag}");
            files.iter().for_each(|(name, content)| folder.put(name, content));
            folder
        }

        /// The same with everything in it staged, which is what later changes are compared with.
        fn repository(tag: &str, files: &[(&str, &str)]) -> Self {
            let folder = Self::new(tag, files);
            for args in [["init", "-q"], ["add", "-A"]] {
                run_tool("/usr/bin/env", &["git", args[0], args[1]], &folder.0);
            }
            folder
        }

        fn put(&self, name: &str, content: &str) {
            let write = "mkdir -p \"$(dirname \"$1\")\" && printf %s \"$2\" >\"$1\"";
            run_tool("/bin/sh", &["-c", write, "sh", name, content], &self.0);
        }

        fn read(&self, name: &str) -> String {
            run_tool("/bin/cat", &[name], &self.0)
        }

        fn remove(&self, name: &str) {
            run_tool("/bin/rm", &[name], &self.0);
        }

        fn directory(&self) -> CanonicalDirectory {
            CanonicalDirectory::new(self.0.to_str().unwrap()).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            run_tool("/bin/rm", &["-rf", &self.0.to_string_lossy()], &std::env::temp_dir());
        }
    }

    /// The real file system; the data root of the host that reads it lasts as long.
    struct RealFs {
        _data: Arc<Folder>,
    }

    impl codepuppy_workspace::WorkspaceFsPorts for RealFs {
        fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
            codepuppy_platform::PlatformWorkspaceFs.resolve_realpath(raw)
        }
    }

    /// A host over the real file system, started in `folder` when there is one.
    fn real_host(folder: Option<&Folder>, adapt: impl FnOnce(&mut HostEnvironment)) -> DesktopHost {
        host_over(&Arc::new(Folder::new("data", &[])), folder, adapt)
    }

    /// [`real_host`] with its data root in `data`, where an earlier one may have had it.
    fn host_over(data: &Arc<Folder>, folder: Option<&Folder>, adapt: impl FnOnce(&mut HostEnvironment)) -> DesktopHost {
        host_of(composed(data), data, folder, adapt)
    }

    fn composed(data: &Folder) -> crate::Composition {
        let root = DataRoot::new(data.0.join("root")).unwrap();
        let layout = DataRootLayout { channel: BuildChannel::Dev, root };
        crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap()
    }

    fn host_of(
        composition: crate::Composition,
        data: &Arc<Folder>,
        folder: Option<&Folder>,
        adapt: impl FnOnce(&mut HostEnvironment),
    ) -> DesktopHost {
        let mut environment = HostEnvironment::system(|_| None);
        environment.workspace_fs = Some(Arc::new(RealFs { _data: Arc::clone(data) }));
        adapt(&mut environment);
        let config = crate::bootstrap::launch_config(folder.map(|folder| folder.0.as_path())).unwrap();
        composition.desktop_host(config, environment)
    }

    /// Lets the queued work land and draws, as the window's poll does.
    fn draw(rt: &mut Runtime<WindowShell>) {
        // Once for the look the page asks for when it is first shown, and once for what it found.
        for _ in 0..2 {
            rt.state.host().poll_background();
            rt.state.flush_background();
        }
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
    }

    fn press(rt: &mut Runtime<WindowShell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        draw(rt);
    }

    fn type_text(rt: &mut Runtime<WindowShell>, text: &str) {
        press(rt, FOLDER_INPUT_KEY);
        rt.key(KeyEvent { key: Key::Text(text.to_owned()), mods: Mods::NONE });
        draw(rt);
    }

    pub(super) fn props(host: &DesktopHost, window: WindowId) -> feature_workspace::ViewProps {
        let core = host.core.borrow();
        core.workspace_page_props(window, core.windows.get(&window).unwrap())
    }

    /// Presses the row or button of the page's list `list` that stands at `index`. The files are looked for
    /// under their tab.
    fn choose(rt: &mut Runtime<WindowShell>, window: WindowId, list: &'static str, index: usize) {
        if list == feature_workspace::FILES_KEY && props(rt.state.host(), window).tab != WorkspaceTab::Files {
            press(rt, WorkspaceTab::Files.key());
        }
        rt.state.host().workspace_intent(window, UiIntent::Choose { listbox: list, index }).unwrap();
        draw(rt);
    }

    fn files(host: &DesktopHost, window: WindowId) -> Vec<String> {
        listed(host, window).into_iter().map(|item| item.path).collect()
    }

    /// The rows of the folder `window` is in.
    fn listed(host: &DesktopHost, window: WindowId) -> Vec<feature_workspace::FileTreeItemView> {
        match props(host, window).files {
            feature_workspace::FilesState::Listed(files) => files,
            state => panic!("{state:?}"),
        }
    }

    /// Presses the file at `path` in the list of the folder `window` is in.
    fn open_row(rt: &mut Runtime<WindowShell>, window: WindowId, path: &str) {
        if props(rt.state.host(), window).tab != WorkspaceTab::Files {
            press(rt, WorkspaceTab::Files.key());
        }
        let index = files(rt.state.host(), window).iter().position(|file| file == path);
        choose(rt, window, feature_workspace::FILES_KEY, index.unwrap_or_else(|| panic!("{path} is not listed")));
    }

    /// Shows all that git says of the folder `window` is in.
    fn look_at_all(host: &DesktopHost, window: WindowId) {
        host.workspace_action(window, WorkspaceAction::ShowReview(ReviewShown::All)).unwrap();
    }

    /// Presses the entry `words` of the menu keyed `menu`, which a press opens or, where it has no button, a
    /// right click.
    fn press_entry(rt: &mut Runtime<WindowShell>, menu: &str, words: Message) {
        let (x, y) = rt.find(menu).unwrap_or_else(|| panic!("{menu} not drawn"));
        if menu == feature_workspace::FOLDER_MENU_KEY {
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
        } else {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
        }
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(0.0);
        let label = codepuppy_ui::I18nCatalog::new(Locale::default()).text(words);
        let of_menu = codepuppy_ui::components::popup_key(menu);
        let is_entry = |info: &codepuppy_ui::host::ElementInfo| {
            info.key.as_deref().is_some_and(|key| key.starts_with(&of_menu)) && info.label.as_deref() == Some(label)
        };
        let entry = rt.elements().into_iter().find(is_entry).and_then(|info| info.key);
        press(rt, &entry.unwrap_or_else(|| panic!("{menu} has no {label}")));
    }

    fn changes(host: &DesktopHost, window: WindowId) -> Vec<String> {
        props(host, window).changes.listed().iter().map(|change| change.path.clone()).collect()
    }

    fn page_state(host: &DesktopHost, window: WindowId) -> PreviewPaneState {
        props(host, window).preview.state
    }

    fn shown_text(host: &DesktopHost, window: WindowId) -> Option<String> {
        match page_state(host, window) {
            PreviewPaneState::Ready { body: PreviewBodyView::Text { text, .. }, .. } => Some(text.to_string()),
            _ => None,
        }
    }

    #[test]
    fn a_window_without_a_folder_stays_without_one_until_a_real_folder_is_opened() {
        let data = Arc::new(Folder::new("untouched", &[]));
        let host = host_over(&data, None, |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 1800.0), Env::new(false, 2.0));
        draw(&mut rt);

        let unselected = |host: &DesktopHost| {
            assert_eq!((host.chat(window), props(host, window).directory), (None, None));
            assert!(host.workspaces_snapshot().open.is_empty());
        };
        unselected(&host);
        // The dialog of the system names a folder; closed, it names none. Neither does a path that is
        // relative or not there.
        press(&mut rt, "workspace/choose");
        rt.resolve_file_dialog(None).unwrap();
        draw(&mut rt);
        assert_eq!(host.job_error(window), None);
        unselected(&host);
        for wrong in ["not/absolute", "/nowhere/at/all"] {
            host.core.borrow_mut().own::<WorkspaceScope>().type_in_workspace(window, String::new());
            type_text(&mut rt, wrong);
            press(&mut rt, "workspace/open-folder");
            assert!(matches!(host.job_error(window), Some(HostError::Workspace(DomainError::Identity(_)))));
            assert_eq!(props(&host, window).typed, wrong, "what was typed can be corrected");
            unselected(&host);
        }
        for action in [
            WorkspaceAction::NewTerminal,
            WorkspaceAction::CloseWorkspace,
            WorkspaceAction::ShowFolder { path: String::from("src") },
            WorkspaceAction::Change { path: String::from("a"), seen: None, action: ChangeAction::Revert },
        ] {
            assert_eq!(host.workspace_action(window, action), Err(HostError::NoWorkspace));
        }
        unselected(&host);
        assert!(!data.0.join("root").exists(), "the data root is no folder of the user's, and nothing is stored in it");
    }

    #[test]
    fn a_folder_is_opened_looked_through_changed_and_closed_from_the_page() {
        let files_in = [("src/src/main.rs", "one\n"), ("src/lib.rs", "lib\n"), ("README.md", "# read me\n")];
        let folder = Folder::repository("journey", &files_in);
        let host = real_host(None, |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 2400.0), Env::new(false, 2.0));
        draw(&mut rt);
        type_text(&mut rt, folder.0.to_str().unwrap());
        press(&mut rt, "workspace/open-folder");
        assert_eq!(host.chat(window).unwrap().directory, folder.directory());
        assert_eq!((host.job_error(window), props(&host, window).typed.as_str()), (None, ""));

        // Its folders, down to one of the same name inside another (#1942), and the way back.
        assert_eq!(files(&host, window), ["src", "README.md"]);
        choose(&mut rt, window, feature_workspace::FILES_KEY, 0);
        assert_eq!(files(&host, window), ["src/src", "src/lib.rs"]);
        choose(&mut rt, window, feature_workspace::FILES_KEY, 0);
        assert_eq!(files(&host, window), ["src/src/main.rs"]);
        choose(&mut rt, window, feature_workspace::FILES_KEY, 0);
        assert_eq!(shown_text(&host, window).as_deref(), Some("one\n"));
        assert_eq!(props(&host, window).tab, WorkspaceTab::Preview, "the file has the page");
        press(&mut rt, "workspace/tab-files");
        choose(&mut rt, window, feature_workspace::WAY_KEY, 1);
        assert_eq!(files(&host, window), ["src/src", "src/lib.rs"]);
        choose(&mut rt, window, feature_workspace::WAY_KEY, 0);
        assert_eq!(files(&host, window), ["src", "README.md"]);

        // Its changes: seen, staged and put back.
        folder.put("src/src/main.rs", "two\n");
        folder.put("src/lib.rs", "library\n");
        press_entry(&mut rt, feature_workspace::FOLDER_MENU_KEY, Message::WorkspaceReviewAll);
        assert_eq!(changes(&host, window), ["src/lib.rs", "src/src/main.rs"]);
        let button = |entry, part| codepuppy_ui::action_list_key(feature_workspace::CHANGES_KEY, entry, part);
        press(&mut rt, &button(1, "open"));
        let hunks = props(&host, window).hunks;
        let lines: Vec<&str> = hunks[0].lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(lines, ["one", "two"]);
        assert_eq!(shown_text(&host, window).as_deref(), Some("two\n"));
        press(&mut rt, "workspace/tab-review");
        press(&mut rt, &button(1, "revert"));
        assert_eq!(
            (folder.read("src/src/main.rs").as_str(), changes(&host, window)),
            ("one\n", vec!["src/lib.rs".into()])
        );
        assert_eq!(shown_text(&host, window).as_deref(), Some("one\n"), "the pane shows what is there now");
        press(&mut rt, &button(0, "stage"));
        assert_eq!((folder.read("src/lib.rs").as_str(), changes(&host, window)), ("library\n", Vec::new()));
        assert_eq!(host.job_error(window), None);

        // A new file is not git's to put back: the refusal is said and the file stays.
        folder.put("new.txt", "mine\n");
        press(&mut rt, "workspace/tab-review");
        press(&mut rt, &button(0, "revert"));
        let refused = Some(HostError::Workspace(DomainError::Git(GitError::Refused)));
        assert_eq!((host.job_error(window), folder.read("new.txt").as_str()), (refused, "mine\n"));

        // A deleted file has a diff and no preview.
        folder.remove("README.md");
        press(&mut rt, "workspace/tab-review");
        press(&mut rt, &button(0, "open"));
        assert_eq!(props(&host, window).hunks[0].lines[0].text, "# read me");
        assert_eq!(shown_text(&host, window).as_deref(), Some("one\n"));
        assert_eq!(props(&host, window).tab, WorkspaceTab::Review);

        press(&mut rt, "workspace/tab-files");
        press_entry(&mut rt, feature_workspace::FOLDER_MENU_KEY, Message::WorkspaceClose);
        let closed = props(&host, window);
        assert_eq!((host.chat(window), closed.directory, host.job_error(window)), (None, None, None));
        assert_eq!(closed.preview, feature_workspace::PreviewPaneView::default(), "no trace of the closed folder");
        assert!(host.workspaces_snapshot().open.is_empty() && host.core.borrow().workspace.facts.is_empty());
        let next = host.open_window(Surface::Workspace).window();
        assert_eq!(host.chat(next), None, "a folder closed everywhere is not opened again by itself");
    }

    /// Git cannot read the repository any more after it said that nothing changed: the page does not go on saying
    /// so, whoever asked, and has the changes once Git can.
    #[test]
    fn a_repository_git_cannot_read_is_not_shown_as_one_without_changes() {
        let folder = Folder::repository("unread", &[("a.txt", "a\n")]);
        let host = real_host(Some(&folder), |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 900.0), Env::new(false, 2.0));
        look_at_all(&host, window);
        draw(&mut rt);
        let shown = |rt: &Runtime<WindowShell>| {
            ["workspace/changes-none", "workspace/changes-failed"].map(|key| rt.find(key).is_some())
        };
        assert_eq!(shown(&rt), [true, false]);

        let head = folder.read(".git/HEAD");
        folder.put(".git/HEAD", "broken");
        folder.put("a.txt", "changed\n");
        let file = folder.0.join("a.txt").to_string_lossy().into_owned();
        let event = String::from("evt_1");
        assert!(host.folder_changed(&FolderChange { event, directory: folder.directory(), file }));
        draw(&mut rt);
        assert_eq!((shown(&rt), changes(&host, window)), ([false, true], Vec::new()), "nobody asked");
        look_at_all(&host, window);
        draw(&mut rt);
        assert_eq!((shown(&rt), changes(&host, window)), ([false, true], Vec::new()), "the user looks");

        folder.put(".git/HEAD", &head);
        press(&mut rt, "workspace/changes-read");
        let listed = ([false; 2], vec![String::from("a.txt")]);
        assert_eq!((shown(&rt), changes(&host, window)), listed);

        // The files it listed are there to be read while it cannot.
        folder.put(".git/HEAD", "broken");
        look_at_all(&host, window);
        draw(&mut rt);
        assert_eq!((shown(&rt), changes(&host, window)), listed);
    }

    /// Presses `key` on the page the window shows, without waiting for what is on its way: the next
    /// frame polls and draws that first, and only then hands on the press.
    fn press_as_drawn(rt: &mut Runtime<WindowShell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    }

    fn change_button(entry: usize, part: &str) -> String {
        codepuppy_ui::action_list_key(feature_workspace::CHANGES_KEY, entry, part)
    }

    #[test]
    fn a_row_acts_on_the_file_its_window_drew_whatever_another_window_did_since() {
        let folder = Folder::repository("two-windows", &[("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")]);
        folder.put("a.txt", "a changed\n");
        folder.put("b.txt", "b changed\n");
        let host = real_host(Some(&folder), |_| {});
        let open = || {
            let shell = host.open_window(Surface::Workspace);
            let window = shell.window();
            let mut rt = shell.headless((1280.0, 1800.0), Env::new(false, 2.0));
            look_at_all(&host, window);
            draw(&mut rt);
            assert_eq!(changes(&host, window), ["a.txt", "b.txt"]);
            (window, rt)
        };
        let ((first, mut one), (_, mut two)) = (open(), open());
        draw(&mut one);

        press(&mut two, &change_button(0, "stage"));
        assert_eq!(changes(&host, first), ["b.txt"], "the other window's stage landed for both");
        // The first window still shows a.txt in its first row and b.txt in its second.
        press_as_drawn(&mut one, &change_button(0, "revert"));
        host.flush_background();
        assert_eq!(folder.read("b.txt"), "b changed\n", "a press on a.txt never puts b.txt back");
        assert_eq!(folder.read("a.txt"), "a changed\n", "what was staged is what is there");

        // What another program saved since the row was drawn is not lost: nothing is done, and it says so.
        let changed = Some(HostError::Workspace(DomainError::Git(GitError::Changed)));
        for (part, saved) in [("revert", "another editor\n"), ("stage", "and once more\n")] {
            draw(&mut one);
            folder.put("b.txt", saved);
            press_as_drawn(&mut one, &change_button(0, part));
            host.flush_background();
            host.poll_background();
            assert_eq!((folder.read("b.txt").as_str(), host.job_error(first)), (saved, changed.clone()), "{part}");
            assert_eq!(changes(&host, first), ["b.txt"], "{part}: the list is read again");
        }

        // Once drawn again, the first row is b.txt and the same press means it.
        draw(&mut one);
        press(&mut one, &change_button(0, "revert"));
        assert_eq!((folder.read("b.txt").as_str(), changes(&host, first)), ("b\n", Vec::new()));
        assert_eq!(host.job_error(first), None);

        // The same for the rows of the file tree.
        press(&mut one, "workspace/tab-files");
        folder.remove("a.txt");
        press(&mut two, "workspace/tab-files");
        assert_eq!(files(&host, first), ["b.txt", "c.txt"]);
        press_as_drawn(&mut one, &codepuppy_ui::components::tree_row_key(feature_workspace::FILES_KEY, "b.txt"));
        draw(&mut one);
        assert_eq!(shown_text(&host, first).as_deref(), Some("b\n"), "{:?}", props(&host, first).preview);
    }

    #[test]
    fn a_press_on_the_folder_a_window_has_left_changes_nothing_in_the_one_it_is_in() {
        let left = Folder::repository("left", &[("same.txt", "old\n")]);
        let entered = Folder::repository("entered", &[("same.txt", "old\n")]);
        for folder in [&left, &entered] {
            folder.put("same.txt", "changed\n");
        }
        let host = real_host(Some(&left), |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 1800.0), Env::new(false, 2.0));
        let go_to = |folder: &Folder| {
            let path = folder.0.to_str().unwrap().to_owned();
            host.workspace_action(window, WorkspaceAction::OpenDirectory { path }).unwrap();
            // Once for the folder and once for the look at it.
            for _ in 0..2 {
                host.flush_background();
                host.poll_background();
            }
        };
        let (revert, stage) = (change_button(0, "revert"), change_button(0, "stage"));
        let all = WorkspaceTab::Review;
        for (tab, key) in [
            (all, revert.as_str()),
            (all, &stage),
            (all, &change_button(0, "open")),
            (WorkspaceTab::Terminal, "workspace/terminal-new"),
        ] {
            go_to(&left);
            look_at_all(&host, window);
            host.workspace_action(window, WorkspaceAction::SelectTab(tab)).unwrap();
            draw(&mut rt);
            go_to(&entered);
            look_at_all(&host, window);
            settle(&host);
            press_as_drawn(&mut rt, key);
            host.flush_background();
            assert_eq!([&left, &entered].map(|folder| folder.read("same.txt")), ["changed\n", "changed\n"], "{key}");
            host.workspace_action(window, WorkspaceAction::SelectTab(all)).unwrap();
            settle(&host);
            assert_eq!(changes(&host, window), ["same.txt"], "{key} staged nothing");
            assert_eq!(host.chat(window).unwrap().directory, entered.directory(), "{key}");
            assert!(
                host.window_leases(window).is_empty()
                    && host.preview_pane(window).is_none_or(|pane| pane.history.is_empty())
            );
        }

        // Its tab is the window's own, and drawn again the rows act again.
        go_to(&left);
        draw(&mut rt);
        go_to(&entered);
        press_as_drawn(&mut rt, "workspace/tab-terminal");
        assert_eq!(props(&host, window).tab, WorkspaceTab::Terminal);
        look_at_all(&host, window);
        draw(&mut rt);
        press(&mut rt, &revert);
        assert_eq!([&left, &entered].map(|folder| folder.read("same.txt")), ["changed\n", "old\n"]);
    }

    #[test]
    fn what_was_typed_since_the_last_frame_is_what_a_press_opens() {
        let folder = Folder::new("typed", &[]);
        let host = real_host(None, |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 1800.0), Env::new(false, 2.0));
        draw(&mut rt);
        type_text(&mut rt, "/nowhere");
        host.core.borrow_mut().own::<WorkspaceScope>().type_in_workspace(window, folder.0.to_str().unwrap().to_owned());
        press_as_drawn(&mut rt, "workspace/open-folder");
        host.flush_background();
        assert_eq!(host.chat(window).unwrap().directory, folder.directory());
    }

    #[test]
    fn every_file_of_a_long_folder_is_reached_batch_by_batch_from_any_window() {
        let folder = Folder::new("long", &[]);
        run_tool("/bin/sh", &["-c", "seq -f 'f%04g.txt' 0 4002 | xargs touch"], &folder.0);
        folder.put("f4002.txt", "the last one");
        let host = real_host(Some(&folder), |_| {});
        let [first, second] = [(); 2].map(|()| host.open_window(Surface::Workspace).window());
        host.poll_background();
        host.flush_background();
        // The last row says how many files are not listed; pressing it lists the next batch.
        let last_row = |window| {
            let rows = listed(&host, window);
            (rows.len(), rows.last().unwrap().name.clone())
        };
        let press_row = |window, index| {
            let press = UiIntent::Choose { listbox: feature_workspace::FILES_KEY, index };
            host.workspace_intent(window, press).unwrap();
            host.flush_background();
        };
        assert_eq!(last_row(first), (2001, String::from("… +2003")));
        press_row(first, 2000);
        assert_eq!(last_row(first), (4001, String::from("… +3")));
        // One listing serves both windows, and the other one goes on from what is listed.
        assert_eq!(last_row(second), (4001, String::from("… +3")));
        press_row(second, 4000);
        assert_eq!(last_row(second), (4003, String::from("f4002.txt")));
        press_row(second, 4002);
        assert_eq!(shown_text(&host, second).as_deref(), Some("the last one"));
        assert_eq!((host.job_error(first), host.job_error(second)), (None, None));
    }

    #[test]
    fn a_full_tree_grows_with_the_folder_that_asks_for_more() {
        let folder = Folder::new("full", &[]);
        let host = real_host(Some(&folder), |_| {});
        let [first, second] = [(); 2].map(|()| host.open_window(Surface::Workspace).window());
        let workspace = host.chat(first).unwrap().workspace;
        let loads_more = |window, rows: usize| {
            let of = |index| TreeRow {
                path: format!("src/{index}"),
                name: String::new(),
                depth: 1,
                kind: TreeRowKind::File,
            };
            let rows = (0..rows).map(of).collect();
            let (files, folders) = workspace_binding::tree_items(rows, &BTreeSet::new(), BTreeSet::new());
            host.report_workspace(workspace.clone(), WorkspaceFacts { files, folders, ..Default::default() });
            let more = WorkspaceAction::LoadMoreFiles { folder: String::from("src") };
            host.workspace_action(window, more).unwrap();
            let LookAt::Tree { limits, .. } = host.core.borrow().look_at_tree(&workspace).at else { unreachable!() };
            (limits.folders["src"], limits.rows)
        };
        let next = loads_more(first, FOLDER_ENTRIES);
        assert_eq!(next, (2 * FOLDER_ENTRIES, TREE_ROWS), "the tree has room for the next batch");
        // Whoever loaded them is gone, and the other window goes on from what it sees.
        host.close_window(first);
        assert_eq!(loads_more(second, TREE_ROWS), (3 * FOLDER_ENTRIES, 2 * TREE_ROWS));
    }

    #[test]
    fn another_folder_takes_the_preview_of_the_first_away_at_once() {
        let first = Folder::new("first", &[("secret.md", "of the first folder")]);
        let second = Folder::new("second", &[("other.md", "of the second folder")]);
        let host = real_host(Some(&first), |_| {});
        let window = host.open_window(Surface::Workspace).window();
        let watching = host.open_window(Surface::Workspace).window();
        for window in [window, watching] {
            host.workspace_action(window, WorkspaceAction::OpenFile { path: String::from("secret.md") }).unwrap();
        }
        host.flush_background();
        assert_eq!(shown_text(&host, window).as_deref(), Some("of the first folder"));

        let path = second.0.to_str().unwrap().to_owned();
        host.workspace_action(window, WorkspaceAction::OpenDirectory { path }).unwrap();
        // The step that moves the window is the one that takes the file away: nothing runs between.
        let ended = host.core.borrow_mut().kernel.lanes.folder.finish();
        host.core.borrow_mut().absorb_jobs(ended);
        assert_eq!(host.chat(window).unwrap().directory, second.directory());
        assert_eq!(page_state(&host, window), PreviewPaneState::Empty);
        assert_eq!(shown_text(&host, watching).as_deref(), Some("of the first folder"), "the other window stayed");
    }

    #[test]
    fn an_open_folder_is_switched_for_another_from_the_page_and_its_terminal_waits_for_the_window() {
        let first = Folder::repository("switch-first", &[("one.md", "of the first\n")]);
        let second = Folder::repository("switch-second", &[("two.md", "of the second\n")]);
        let host = real_host(Some(&first), |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 2400.0), Env::new(false, 2.0));
        draw(&mut rt);
        choose(&mut rt, window, feature_workspace::FILES_KEY, 0);
        assert_eq!(shown_text(&host, window).as_deref(), Some("of the first\n"));
        let left = host.chat(window).unwrap().workspace;
        host.workspace_action(window, WorkspaceAction::NewTerminal).unwrap();
        draw(&mut rt);

        // Choosing another folder leaves the open one as it is, and can be given up.
        press(&mut rt, "workspace/tab-files");
        press_entry(&mut rt, feature_workspace::FOLDER_MENU_KEY, Message::WorkspaceSwitchFolder);
        type_text(&mut rt, "/nowhere");
        press(&mut rt, "workspace/open-folder");
        assert!(matches!(host.job_error(window), Some(HostError::Workspace(DomainError::Identity(_)))));
        assert_eq!(
            host.chat(window).unwrap().directory,
            first.directory(),
            "a folder that is not there changes nothing"
        );
        press(&mut rt, "workspace/keep-folder");
        assert!(rt.find("workspace/open-folder").is_none() && props(&host, window).typed.is_empty());

        press_entry(&mut rt, feature_workspace::FOLDER_MENU_KEY, Message::WorkspaceSwitchFolder);
        type_text(&mut rt, second.0.to_str().unwrap());
        press(&mut rt, "workspace/open-folder");
        assert_eq!(host.chat(window).unwrap().directory, second.directory());
        assert_eq!((host.job_error(window), props(&host, window).switching), (None, false));
        assert_eq!(files(&host, window), ["two.md"]);
        assert_eq!(page_state(&host, window), PreviewPaneState::Empty, "the first folder's file went with it");
        assert!(props(&host, window).terminals.is_empty(), "the page has nothing of the first folder");
        let kept = host.window_leases(window);
        assert_eq!(kept.len(), 1, "the terminal of the first folder is still the window's");
        let open_as = |id: &WorkspaceId| {
            let open = host.workspaces_snapshot().open.into_iter().find(|open| open.id == *id);
            open.map(|open| (open.windows, open.terminals))
        };
        assert_eq!(open_as(&left), Some((Vec::new(), kept.clone())), "nobody looks at it, but it has a terminal");
        let next = host.open_window(Surface::Workspace).window();
        assert_eq!(
            host.chat(next).unwrap().directory,
            second.directory(),
            "new windows start in the folder chosen last"
        );

        // Closing the second folder is not closing the first one, and the way back leads to the same one.
        press_entry(&mut rt, feature_workspace::FOLDER_MENU_KEY, Message::WorkspaceClose);
        assert_eq!((host.chat(window), host.window_leases(window)), (None, kept.clone()));
        type_text(&mut rt, first.0.to_str().unwrap());
        press(&mut rt, "workspace/open-folder");
        assert_eq!(host.chat(window).unwrap().workspace, left);
        assert_eq!(props(&host, window).terminals.len(), 1);
        assert_eq!(props(&host, window).selected_terminal, Some(kept[0].lease_id));
        assert_eq!(shown_text(&host, window).as_deref(), Some("of the first\n"));
        press_entry(&mut rt, feature_workspace::FOLDER_MENU_KEY, Message::WorkspaceClose);
        assert_eq!((host.window_leases(window), open_as(&left)), (Vec::new(), None));
    }

    #[test]
    fn the_command_that_chooses_a_folder_also_chooses_another_one() {
        let (first, second) = (Folder::new("command-first", &[]), Folder::new("command-second", &[]));
        let host = real_host(Some(&first), |_| {});
        let shell = host.open_window(Surface::Models);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 1800.0), Env::new(false, 2.0));
        draw(&mut rt);
        host.run_command(window, Command::WorkspaceChoose).unwrap();
        draw(&mut rt);
        rt.resolve_file_dialog(Some(second.0.clone())).unwrap();
        // The answer comes with the first of them.
        draw(&mut rt);
        draw(&mut rt);
        assert_eq!(host.chat(window).unwrap().directory, second.directory());
        assert_eq!(host.window(window).unwrap().surface, Surface::Conversation, "a new chat begins there");

        // Where the system shows no dialog, the page where a path can be typed comes instead.
        host.folder_chosen(window, Err(codepuppy_contracts::system::SystemFailure::Unknown));
        draw(&mut rt);
        assert_eq!(host.job_error(window), Some(HostError::OperationRefused(Message::WorkspaceOpenProjectFailed)));
        type_text(&mut rt, first.0.to_str().unwrap());
        press(&mut rt, "workspace/open-folder");
        assert_eq!(host.chat(window).unwrap().directory, first.directory());
        assert_eq!((host.job_error(window), props(&host, window).switching), (None, false));
    }

    #[test]
    fn a_picture_the_clipboard_cannot_hold_is_to_be_saved_and_any_other_tried_again() {
        use codepuppy_contracts::system::SystemFailure;
        let host = real_host(None, |_| {});
        let window = host.open_window(Surface::Workspace).window();
        for (failure, message) in [
            (SystemFailure::Unsupported, Message::WorkspaceImageTooLarge),
            (SystemFailure::Unknown, Message::WorkspaceImageNotCopied),
        ] {
            host.picture_not_copied(window, failure);
            assert_eq!(host.job_error(window), Some(HostError::OperationRefused(message)));
        }
    }

    /// Lets the start of `host` and what follows from it end.
    fn settle(host: &DesktopHost) {
        for _ in 0..3 {
            host.poll_background();
            host.flush_background();
        }
    }

    #[test]
    fn the_folder_open_last_is_opened_again_by_the_next_start_and_none_is_when_none_was() {
        let data = Arc::new(Folder::new("restart", &[]));
        let (first, second) = (Folder::new("restart-first", &[]), Folder::new("restart-second", &[]));
        let start = |folder: Option<&Folder>| {
            let host = host_over(&data, folder, |_| {});
            let window = host.open_window(Surface::Workspace).window();
            settle(&host);
            (host, window)
        };
        let directory = |host: &DesktopHost, window| host.chat(window).map(|chat| chat.directory);
        let open = |host: &DesktopHost, window, folder: &Folder| {
            let path = folder.0.to_str().unwrap().to_owned();
            host.workspace_action(window, WorkspaceAction::OpenDirectory { path }).unwrap();
            settle(host);
        };

        let (host, window) = start(None);
        assert_eq!(directory(&host, window), None, "a user who never opened a folder has none");
        assert!(!data.0.join("root").exists());
        open(&host, window, &first);
        open(&host, window, &second);
        drop(host);

        let (host, window) = start(None);
        assert_eq!(directory(&host, window), Some(second.directory()));
        assert_eq!(directory(&host, host.open_window(Surface::Models).window()), Some(second.directory()));
        drop(host);

        // The folder on the command line comes first, and is the last one then.
        let (host, window) = start(Some(&first));
        assert_eq!(directory(&host, window), Some(first.directory()));
        drop(host);
        let (host, window) = start(None);
        assert_eq!(directory(&host, window), Some(first.directory()));
        // One that was closed is not opened again by itself.
        host.workspace_action(window, WorkspaceAction::CloseWorkspace).unwrap();
        settle(&host);
        drop(host);
        let (host, window) = start(None);
        assert_eq!(directory(&host, window), None);

        // A folder that is gone leaves the window without one, and is not forgotten.
        let gone = Folder::new("restart-gone", &[]);
        open(&host, window, &gone);
        let path = gone.directory();
        drop((host, gone));
        let (host, window) = start(None);
        assert_eq!((directory(&host, window), host.job_error(window)), (None, None));
        let state = host.app_state().unwrap().state();
        assert_eq!(state.last_active_workspace, Some(path));
    }

    fn platform_model(name: &str) -> codepuppy_contracts::models::ModelKey {
        use codepuppy_contracts::models::{ModelId, ModelKey, ModelSource, ProviderId};
        let (provider_id, model_id) = (ProviderId::new("codepuppy").unwrap(), ModelId::new(name).unwrap());
        ModelKey { source: ModelSource::Platform, provider_id, model_id }
    }

    #[test]
    fn the_folder_and_the_model_of_the_last_run_are_both_there_after_a_restart() {
        let data = Arc::new(Folder::new("restart-both", &[]));
        let folder = Folder::new("restart-both-folder", &[]);
        let model = platform_model("fable");
        let start = |folder: Option<&Folder>| {
            let host = host_over(&data, folder, |environment| environment.start = StartOrder::AfterFirstFrame);
            let shell = host.open_window(Surface::Workspace);
            let window = shell.window();
            shell.headless((1280.0, 1800.0), Env::new(false, 2.0)).frame(0.0);
            host.schedule_l2_restore();
            settle(&host);
            (host, window)
        };
        let (host, window) = start(Some(&folder));
        host.models_action(window, feature_models::FeatureAction::Select(model.clone())).unwrap();
        settle(&host);
        drop(host);

        let (host, window) = start(None);
        assert_eq!(host.chat(window).map(|chat| chat.directory), Some(folder.directory()));
        assert_eq!(host.app_state().unwrap().state().window.selected_model, Some(model), "as the one used last");
        assert_eq!(host.window_models(window).selected, None, "which is nobody's choice in this run");
    }

    #[test]
    fn what_two_lanes_write_down_for_the_next_start_is_all_there_then() {
        let data = Arc::new(Folder::new("two-writers", &[]));
        let host = host_over(&data, None, |_| {});
        let store = host.core.borrow().workspace.app_state.clone();
        let together = std::sync::Barrier::new(2);
        for round in 0..40 {
            let folder = CanonicalDirectory::new(format!("/work/{round}")).unwrap();
            let model = platform_model(&format!("fable-{round}"));
            std::thread::scope(|scope| {
                for command in [
                    AppStateCommand::SetLastActiveWorkspace(Some(folder.clone())),
                    AppStateCommand::SetSelectedModel(Some(model.clone())),
                ] {
                    let (store, together) = (store.clone(), &together);
                    scope.spawn(move || {
                        together.wait();
                        store.update(command).unwrap();
                    });
                }
            });
            let state = store.read().unwrap().state();
            assert_eq!((state.last_active_workspace, state.window.selected_model), (Some(folder), Some(model)));
        }
    }

    #[test]
    fn many_threads_saving_different_app_state_fields_at_once_lose_nothing_after_restart() {
        use codepuppy_contracts::models::ProviderId;
        use codepuppy_workspace::{InterfaceLanguage, LayoutChange};

        let data = Arc::new(Folder::new("many-writers", &[]));
        let host = host_over(&data, None, |_| {});
        let store = host.core.borrow().workspace.app_state.clone();
        let together = std::sync::Barrier::new(6);
        for round in 0..10 {
            let folder = CanonicalDirectory::new(format!("/work/round-{round}")).unwrap();
            let model = platform_model(&format!("fable-{round}"));
            let service = ProviderId::new(format!("svc-{round}")).unwrap();
            let language = if round % 2 == 0 { InterfaceLanguage::Chinese } else { InterfaceLanguage::English };
            let width = 260 + round as u16;
            let version = format!("0.4.{round}");
            let commands = [
                AppStateCommand::ChangeSidebar(LayoutChange::ResizeSidebar(width)),
                AppStateCommand::SetLanguage(language),
                AppStateCommand::SetLastActiveWorkspace(Some(folder.clone())),
                AppStateCommand::SetSelectedModel(Some(model.clone())),
                AppStateCommand::SetServiceOff { service: service.clone(), is_off: true },
                AppStateCommand::SetLastVersion(version.clone()),
            ];
            std::thread::scope(|scope| {
                for command in commands {
                    let (store, together) = (store.clone(), &together);
                    scope.spawn(move || {
                        together.wait();
                        store.update(command).unwrap();
                    });
                }
            });
            let restarted = host_over(&data, None, |_| {});
            let state = restarted.app_state().unwrap().state();
            assert_eq!(state.sidebar.width, Some(width), "round {round}: sidebar");
            assert_eq!(state.language, Some(language), "round {round}: language");
            assert_eq!(state.last_active_workspace, Some(folder), "round {round}: folder");
            assert_eq!(state.window.selected_model, Some(model), "round {round}: model");
            assert!(state.services_off.contains(&service), "round {round}: service off");
            assert_eq!(state.last_version, Some(version), "round {round}: version");
        }
    }

    #[test]
    fn two_independent_stores_on_the_same_root_keep_both_changes() {
        use codepuppy_workspace::{InterfaceLanguage, LayoutChange};

        let data = Arc::new(Folder::new("two-stores", &[]));
        let one = host_over(&data, None, |_| {}).core.borrow().workspace.app_state.clone();
        let other = host_over(&data, None, |_| {}).core.borrow().workspace.app_state.clone();
        let together = std::sync::Barrier::new(2);
        for round in 0..15 {
            let folder = CanonicalDirectory::new(format!("/work/proc-{round}")).unwrap();
            let language = if round % 2 == 0 { InterfaceLanguage::Chinese } else { InterfaceLanguage::English };
            let width = 250 + round as u16;
            std::thread::scope(|scope| {
                let (one, b1, folder) = (one.clone(), &together, folder.clone());
                scope.spawn(move || {
                    b1.wait();
                    one.update(AppStateCommand::SetLastActiveWorkspace(Some(folder))).unwrap();
                });
                let (other, b2) = (other.clone(), &together);
                scope.spawn(move || {
                    b2.wait();
                    other
                        .update_many(&[
                            AppStateCommand::SetLanguage(language),
                            AppStateCommand::ChangeSidebar(LayoutChange::ResizeSidebar(width)),
                        ])
                        .unwrap();
                });
            });
            let restarted = host_over(&data, None, |_| {});
            let state = restarted.app_state().unwrap().state();
            assert_eq!(state.last_active_workspace, Some(folder), "round {round}");
            assert_eq!(state.language, Some(language), "round {round}");
            assert_eq!(state.sidebar.width, Some(width), "round {round}");
        }
    }

    #[test]
    fn a_chosen_model_that_cannot_be_saved_to_disk_reports_the_failure_to_its_window() {
        let data = Arc::new(Folder::new("model-readonly", &[]));
        let host = host_over(&data, None, |_| {});
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);
        let state_dir = data.0.join("root/state").to_string_lossy().into_owned();
        run_tool("/bin/sh", &["-c", "mkdir -p \"$1\" && chmod 500 \"$1\"", "sh", &state_dir], &data.0);
        let model = platform_model("fable");
        host.models_action(window, feature_models::FeatureAction::Select(model)).unwrap();
        settle(&host);
        let error = host.job_error(window);
        run_tool("/bin/chmod", &["700", &state_dir], &data.0);
        assert_eq!(
            error,
            Some(HostError::AppState(AppStateWriteError::Write(MutationFailure::Definite {
                error: StorageFailure::PermissionDenied,
            })))
        );
    }

    #[test]
    fn a_sidebar_change_that_could_not_be_saved_stays_silent_and_the_next_change_writes_the_whole_wish() {
        let data = Arc::new(Folder::new("sidebar-readonly", &[]));
        let host = host_over(&data, None, |environment| environment.start = StartOrder::AfterFirstFrame);
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        shell.headless((1280.0, 900.0), Env::new(false, 2.0)).frame(0.0);
        host.schedule_l2_restore();
        settle(&host);

        let state_dir = data.0.join("root/state").to_string_lossy().into_owned();
        run_tool("/bin/sh", &["-c", "mkdir -p \"$1\" && chmod 500 \"$1\"", "sh", &state_dir], &data.0);
        host.show_column(window, Column::Sidebar, false);
        settle(&host);
        // Polling again while disk is unwritable must not spin-retry failed sidebar writes.
        host.poll_background();
        assert_eq!(host.pending_background_jobs(), 0);
        let silent = host.job_error(window);
        run_tool("/bin/chmod", &["700", &state_dir], &data.0);
        assert_eq!(silent, None, "sidebar write failure stays silent");

        host.run_command(window, Command::ZoomIn).unwrap();
        settle(&host);
        drop(host);

        let restarted = host_over(&data, None, |_| {});
        let sidebar = restarted.app_state().unwrap().state().sidebar;
        assert!(sidebar.is_closed, "the earlier sidebar close is written with the next change: {sidebar:?}");
        assert_eq!(sidebar.zoom, Some(120), "and the next change is written too: {sidebar:?}");
    }

    /// The disk takes nothing while the user closes a project and opens another one. Both are put on record as soon as
    /// it does, later in this run or as it ends, and the next run starts from that.
    #[test]
    fn a_project_closed_while_the_disk_refuses_is_closed_in_the_next_run_and_the_one_opened_since_is_open() {
        for is_ended in [false, true] {
            let data = Arc::new(Folder::new("projects-refused", &[]));
            let (closed, opened) = (Folder::new("project-closed", &[]), Folder::new("project-opened", &[]));
            let clock = Arc::new(codepuppy_contracts::ports::ManualClock::default());
            let host = host_over(&data, None, |environment| environment.clock = clock.clone());
            let window = host.open_window(Surface::Workspace).window();
            let act = |action| {
                host.workspace_action(window, action).unwrap();
                settle(&host);
            };
            let open =
                |folder: &Folder| act(WorkspaceAction::OpenDirectory { path: folder.directory().as_str().into() });
            let projects = |host: &DesktopHost| {
                let projects = host.core.borrow().workspace.projects.clone();
                [&closed, &opened].map(|folder| projects.holds(&folder.directory()))
            };
            let may = |mode: &str| {
                let script = "chmod \"$1\" root/state root/state/fence";
                run_tool("/bin/sh", &["-c", script, "sh", mode], &data.0);
            };
            open(&closed);
            may("500");
            act(WorkspaceAction::CloseWorkspace);
            open(&opened);
            // Nothing is asked of the disk again at once, and nobody is told.
            host.poll_background();
            let now = (host.pending_background_jobs(), host.job_error(window), projects(&host));
            may("700");
            if is_ended {
                host.shutdown(LONG);
            } else {
                clock.advance_millis(5_000);
                settle(&host);
            }
            drop(host);

            let next = host_over(&data, None, |_| {});
            let window = next.open_window(Surface::Workspace).window();
            settle(&next);
            let begins_in = next.chat(window).map(|chat| chat.directory);
            assert_eq!(
                (projects(&next), begins_in, now),
                ([false, true], Some(opened.directory()), (0, None, [false, true])),
                "is_ended: {is_ended}",
            );
        }
    }

    /// The lane has no place as the user goes to a chat of a folder that is no project any more. It is one again at the
    /// next look: until then whoever works there may write nothing without asking.
    #[test]
    fn a_folder_the_user_goes_back_to_is_their_project_once_the_lane_has_a_place() {
        let (data, folder) = (Arc::new(Folder::new("taken-late", &[])), Folder::new("project-taken", &[]));
        let host = host_over(&data, None, |_| {});
        let window = host.open_window(Surface::Workspace).window();
        let path = folder.directory().as_str().to_owned();
        host.workspace_action(window, WorkspaceAction::OpenDirectory { path }).unwrap();
        settle(&host);
        let projects = host.core.borrow().workspace.projects.clone();
        projects.close(folder.directory());
        let is_project = || projects.holds(&folder.directory());
        let held = host.core.borrow_mut().fill_lane(LaneName::Folder);
        host.core.borrow_mut().takes_folder(window);
        drop(held);
        host.core.borrow_mut().empty_lane(LaneName::Folder);
        assert!(!is_project(), "there was no place");
        host.poll_background();
        host.core.borrow_mut().empty_lane(LaneName::Folder);
        assert!(is_project());
    }

    #[test]
    fn a_damaged_app_state_file_is_kept_as_it_is_and_reported_for_model_choice() {
        let data = Arc::new(Folder::new("damaged-app-state", &[]));
        data.put("root/state/app.json", "{\"v\":1,\"pendingRuns\":[]}");
        let host = host_over(&data, None, |environment| environment.start = StartOrder::AfterFirstFrame);
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        shell.headless((1280.0, 900.0), Env::new(false, 2.0)).frame(0.0);
        host.schedule_l2_restore();
        settle(&host);

        host.show_column(window, Column::Sidebar, false);
        settle(&host);
        assert_eq!(host.job_error(window), None);
        assert_eq!(data.read("root/state/app.json"), "{\"v\":1,\"pendingRuns\":[]}");

        host.models_action(window, feature_models::FeatureAction::Select(platform_model("fable"))).unwrap();
        settle(&host);
        assert_eq!(host.job_error(window), Some(HostError::AppState(AppStateWriteError::Corrupt)));
        assert_eq!(data.read("root/state/app.json"), "{\"v\":1,\"pendingRuns\":[]}");

        // An unreadable file (mode 000) is also kept as it is and reported for model choice.
        let app_file = data.0.join("root/state/app.json").to_string_lossy().into_owned();
        run_tool("/bin/chmod", &["000", &app_file], &data.0);
        host.models_action(window, feature_models::FeatureAction::Select(platform_model("opus"))).unwrap();
        settle(&host);
        let unreadable = host.job_error(window);
        run_tool("/bin/chmod", &["600", &app_file], &data.0);
        assert_eq!(unreadable, Some(HostError::AppState(AppStateWriteError::Read(StorageFailure::PermissionDenied))));
        assert_eq!(data.read("root/state/app.json"), "{\"v\":1,\"pendingRuns\":[]}");
    }

    #[test]
    fn failed_version_and_sidebar_writes_land_with_the_next_language_save_and_drop_on_clear() {
        use codepuppy_workspace::InterfaceLanguage;

        const CHANGELOG: &str = "# Changelog\n\n## [0.5.0] - 2027-01-01\n\n- new\n";
        let data = Arc::new(Folder::new("deferred-app-state", &[]));
        let seed = host_over(&data, None, |_| {});
        seed.core.borrow().workspace.app_state.update(AppStateCommand::SetLastVersion(String::from("0.4.0"))).unwrap();
        drop(seed);

        let state_dir = data.0.join("root/state").to_string_lossy().into_owned();
        run_tool("/bin/chmod", &["500", &state_dir], &data.0);
        let host = host_over(&data, None, |environment| {
            environment.start = StartOrder::AfterFirstFrame;
            environment.system.version = String::from("0.5.0");
            environment.system.changelog = CHANGELOG;
        });
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        shell.headless((1280.0, 900.0), Env::new(false, 2.0)).frame(0.0);
        host.schedule_l2_restore();
        settle(&host);
        host.show_column(window, Column::Sidebar, false);
        settle(&host);
        run_tool("/bin/chmod", &["700", &state_dir], &data.0);

        host.settings_action(window, SettingsAction::SetLanguage(Locale::ZhCn)).unwrap();
        settle(&host);
        drop(host);

        let restarted = host_over(&data, None, |_| {});
        let state = restarted.app_state().unwrap().state();
        assert_eq!(state.last_version.as_deref(), Some("0.5.0"), "failed version write must land with language");
        assert!(state.sidebar.is_closed, "failed sidebar write must land with language");
        assert_eq!(state.language, Some(InterfaceLanguage::Chinese));
        drop(restarted);

        // Clearing the data root drops deferred silent writes so they never reappear afterwards.
        let data_clear = Arc::new(Folder::new("deferred-clear", &[]));
        let state_clear = data_clear.0.join("root/state").to_string_lossy().into_owned();
        run_tool("/bin/sh", &["-c", "mkdir -p \"$1\" && chmod 500 \"$1\"", "sh", &state_clear], &data_clear.0);
        let host = host_over(&data_clear, None, |environment| {
            environment.start = StartOrder::AfterFirstFrame;
            environment.system.version = String::from("0.5.0");
            environment.system.changelog = CHANGELOG;
        });
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        shell.headless((1280.0, 900.0), Env::new(false, 2.0)).frame(0.0);
        host.schedule_l2_restore();
        settle(&host);
        host.show_column(window, Column::Sidebar, false);
        settle(&host);
        run_tool("/bin/chmod", &["700", &state_clear], &data_clear.0);

        host.clear_as_asked(window, ClearLevel::Data).unwrap();
        let deadline = Instant::now() + LONG;
        while !matches!(host.clear_phase(), ClearPhase::Completed { .. }) {
            assert!(Instant::now() < deadline, "clear did not finish: {:?}", host.clear_phase());
            host.poll_background();
            std::thread::sleep(Duration::from_millis(5));
        }
        host.settings_action(window, SettingsAction::SetLanguage(Locale::EnUs)).unwrap();
        settle(&host);
        drop(host);

        let after_clear = host_over(&data_clear, None, |_| {}).app_state().unwrap().state();
        assert_eq!(after_clear.language, Some(InterfaceLanguage::English));
        assert!(!after_clear.sidebar.is_closed, "pre-clear sidebar wish must be dropped");
        assert_eq!(after_clear.last_version, None, "pre-clear version wish must be dropped");
    }

    #[test]
    fn app_state_writes_run_and_lock_off_the_frame_thread() {
        use std::thread::ThreadId;

        struct RecordingHardening {
            threads: Arc<std::sync::Mutex<Vec<ThreadId>>>,
        }

        impl codepuppy_storage::WriteHardening for RecordingHardening {
            fn restrict_to_owner(&self, path: &Path) -> std::io::Result<()> {
                codepuppy_platform::restrict_file_to_owner(path)
            }

            fn sync_directory(&self, directory: &Path) -> std::io::Result<()> {
                self.threads.lock().unwrap().push(std::thread::current().id());
                codepuppy_platform::sync_directory(directory)
            }

            fn exchange(&self, one: &Path, other: &Path) -> std::io::Result<()> {
                self.threads.lock().unwrap().push(std::thread::current().id());
                codepuppy_platform::exchange(one, other)
            }
        }

        let data = Arc::new(Folder::new("off-frame-write", &[]));
        let mut composition = composed(&data);
        let threads = Arc::new(std::sync::Mutex::new(Vec::new()));
        composition.app_state =
            AppStateFileStore::new(&composition.layout, Arc::new(RecordingHardening { threads: Arc::clone(&threads) }));
        let host = host_of(composition, &data, None, |_| {});
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);

        let frame = std::thread::current().id();
        host.models_action(window, feature_models::FeatureAction::Select(platform_model("fable"))).unwrap();
        settle(&host);
        host.settings_action(window, SettingsAction::SetLanguage(Locale::ZhCn)).unwrap();
        settle(&host);

        let recorded = threads.lock().unwrap().clone();
        assert!(!recorded.is_empty(), "real app-state writes must run through the store");
        assert!(
            recorded.iter().all(|thread| *thread != frame),
            "app-state write ran on the frame thread: {recorded:?}"
        );
    }

    #[test]
    fn a_link_or_a_folder_chosen_meanwhile_is_not_replaced_by_the_last_one() {
        let data = Arc::new(Folder::new("overtaken", &[]));
        let (last, chosen) = (Folder::new("overtaken-last", &[]), Folder::new("overtaken-chosen", &[]));
        let host = host_over(&data, Some(&last), |_| {});
        host.open_window(Surface::Workspace);
        settle(&host);
        drop(host);

        // The window goes to a folder of its own while the last one is still looked up.
        let host = host_over(&data, None, |_| {});
        let window = host.open_window(Surface::Workspace).window();
        host.poll_background();
        let path = chosen.0.to_str().unwrap().to_owned();
        host.core.borrow_mut().workspace.attach(&chosen.directory(), window, true).unwrap();
        let workspace = host
            .workspaces_snapshot()
            .open
            .iter()
            .find(|open| open.directory == chosen.directory())
            .unwrap()
            .id
            .clone();
        host.core.borrow_mut().enter_chat(window, workspace, chosen.directory(), None);
        settle(&host);
        assert_eq!(host.chat(window).unwrap().directory.as_str(), path);
        let open = host.workspaces_snapshot().open;
        assert_eq!(open.len(), 1, "the folder nobody went to is not left open");
        drop(host);

        // A link that was there before the first window says where to go.
        let host = host_over(&data, None, |_| {});
        host.ingest_deep_link("codepuppy://settings").unwrap();
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);
        assert_eq!(host.chat(window), None);
    }

    fn line_row(host: &DesktopHost, window: WindowId, text: &str) -> usize {
        let draft = props(host, window).draft.unwrap();
        let selected = draft.selected;
        let at = draft.lines.iter().position(|(_, line)| line == text).unwrap();
        // The two rows that change the selected line stand below it.
        at + if selected.is_some_and(|selected| draft.lines[at].0 > selected) { 2 } else { 0 }
    }

    #[test]
    fn a_file_is_edited_saved_seen_as_a_diff_and_put_back_from_the_page() {
        let folder = Folder::repository("edit", &[("src.sh", "#!/bin/sh\necho one\necho two\n"), ("other.md", "x\n")]);
        run_tool("/bin/chmod", &["755", "src.sh"], &folder.0);
        run_tool("/usr/bin/env", &["git", "add", "-A"], &folder.0);
        let host = real_host(Some(&folder), |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 3200.0), Env::new(false, 2.0));
        draw(&mut rt);
        let open = |rt: &mut Runtime<WindowShell>, path: &str| {
            open_row(rt, window, path);
        };
        open(&mut rt, "src.sh");
        press_entry(&mut rt, feature_workspace::FILE_MENU_KEY, Message::WorkspaceFileEdit);
        let draft = |host: &DesktopHost| props(host, window).draft;
        assert_eq!(draft(&host).unwrap().lines.len(), 3);

        // One line is changed, one added below it.
        choose(&mut rt, window, feature_workspace::DRAFT_KEY, line_row(&host, window, "echo one"));
        assert_eq!(props(&host, window).typed, "echo one", "the line is there to be typed on");
        type_text(&mut rt, " more");
        let row = line_row(&host, window, "echo one more");
        choose(&mut rt, window, feature_workspace::DRAFT_KEY, row + 1);
        type_text(&mut rt, "echo added");
        let edited = "#!/bin/sh\necho one more\necho added\necho two\n";
        assert_eq!(folder.read("src.sh"), "#!/bin/sh\necho one\necho two\n", "nothing is written before it is saved");
        let parts = draft(&host).unwrap().diff;
        let diff = parts[0]
            .lines
            .iter()
            .filter(|line| line.kind != feature_workspace::DiffLineKind::Context)
            .map(|line| &line.text);
        assert_eq!(diff.collect::<Vec<_>>(), ["echo one", "echo one more", "echo added"]);

        // Another file, and back: what was typed is still there and marked.
        open(&mut rt, "other.md");
        assert!(draft(&host).is_none() && props(&host, window).typed.is_empty());
        let marked = |host: &DesktopHost| {
            let files = listed(host, window).into_iter().filter(|file| file.dirty);
            files.map(|file| file.path).collect::<Vec<_>>()
        };
        assert_eq!(marked(&host), ["src.sh"]);
        open(&mut rt, "src.sh");
        press_entry(&mut rt, feature_workspace::FILE_MENU_KEY, Message::WorkspaceFileEdit);
        assert_eq!(props(&host, window).typed, "echo added");

        press(&mut rt, "workspace/file-save");
        assert_eq!((folder.read("src.sh").as_str(), host.job_error(window)), (edited, None));
        assert_eq!(run_tool("/usr/bin/stat", &["-f", "%Lp", "src.sh"], &folder.0).trim(), "755", "it can still be run");
        assert!(draft(&host).is_none() && marked(&host).is_empty());
        assert_eq!(props(&host, window).auto_save, feature_workspace::AutoSaveStatus::Saved);
        assert_eq!(shown_text(&host, window).as_deref(), Some(edited), "the preview shows the saved text");

        // The diff is there without looking for it, and puts the file back.
        look_at_all(&host, window);
        draw(&mut rt);
        assert_eq!(changes(&host, window), ["src.sh"]);
        let lines: Vec<String> = props(&host, window).hunks[0].lines.iter().map(|line| line.text.clone()).collect();
        assert_eq!(lines, ["#!/bin/sh", "echo one", "echo one more", "echo added", "echo two"]);
        press(&mut rt, &change_button(0, "revert"));
        assert_eq!(folder.read("src.sh"), "#!/bin/sh\necho one\necho two\n");
        assert_eq!(changes(&host, window), Vec::<String>::new());
        assert_eq!(run_tool("/usr/bin/env", &["git", "status", "--porcelain"], &folder.0), "A  other.md\nA  src.sh\n");
        assert_eq!(shown_text(&host, window).as_deref(), Some("#!/bin/sh\necho one\necho two\n"));
    }

    #[test]
    fn a_save_never_writes_over_what_somebody_else_wrote_and_an_edit_given_up_writes_nothing() {
        let folder = Folder::new("conflict", &[("a.txt", "one\n")]);
        let host = real_host(Some(&folder), |_| {});
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);
        let act = |action: WorkspaceAction| {
            host.record_intent_result(window, host.workspace_action(window, action));
            settle(&host);
        };
        let type_line = |text: &str| {
            host.core.borrow_mut().own::<WorkspaceScope>().type_in_workspace(window, text.to_owned());
        };
        let a = || String::from("a.txt");
        act(WorkspaceAction::OpenFile { path: a() });
        act(WorkspaceAction::EditFile { path: a() });
        type_line("mine");
        folder.put("a.txt", "theirs\n");
        act(WorkspaceAction::SaveFile { path: a() });
        assert_eq!(folder.read("a.txt"), "theirs\n");
        let page = props(&host, window);
        assert_eq!(page.draft.unwrap().problem.unwrap().message, Message::WorkspaceFileChangedOutside);
        assert_eq!((page.typed.as_str(), page.auto_save), ("mine", feature_workspace::AutoSaveStatus::Failed));

        act(WorkspaceAction::DiscardFile { path: a() });
        assert!(props(&host, window).draft.is_none() && props(&host, window).typed.is_empty());
        assert_eq!(folder.read("a.txt"), "theirs\n");
        assert_eq!(shown_text(&host, window).as_deref(), Some("theirs\n"), "the pane shows what is there now");
        // From there on it is edited and saved like any other file.
        act(WorkspaceAction::EditFile { path: a() });
        type_line("ours");
        act(WorkspaceAction::SaveFile { path: a() });
        assert_eq!((folder.read("a.txt").as_str(), host.job_error(window)), ("ours\n", None));

        // What empties the typed line from outside, as clearing the data does, empties no line of a file.
        act(WorkspaceAction::EditFile { path: a() });
        type_line("kept");
        {
            let mut core = host.core.borrow_mut();
            core.preview(codepuppy_preview::Command::Close { window }).unwrap();
            let _ = core.windows.get_mut(&window).unwrap().reset_for_data_clear();
        }
        settle(&host);
        act(WorkspaceAction::OpenFile { path: a() });
        act(WorkspaceAction::EditFile { path: a() });
        assert_eq!((props(&host, window).typed.as_str(), folder.read("a.txt").as_str()), ("kept", "ours\n"));
    }

    /// What went wrong as `window` drew it last: on its pages and in its notice.
    fn said(host: &DesktopHost, window: WindowId) -> Vec<&'static str> {
        fn alerts(node: &Node, found: &mut Vec<&'static str>) {
            match node {
                Node::Alert { message, .. } => found.push(message),
                _ => node.children().iter().for_each(|child| alerts(child, found)),
            }
        }
        let (shown, mut found) = (host.presented(window).unwrap(), Vec::new());
        shown.places.values().for_each(|node| alerts(node, &mut found));
        found
    }

    /// The disk of this computer, except for the next write and what it reads meanwhile.
    struct Faulty {
        _records: Folder,
        disk: FolderDisk,
        writes: AtomicUsize,
        /// How the next write goes wrong.
        write: Mutex<Option<Fault>>,
        unreadable: AtomicBool,
        /// What lies beside its files.
        beside: Mutex<KeptBeside>,
    }

    #[derive(Clone, Copy)]
    enum Fault {
        /// Nothing is written.
        Refused(FileFailure),
        /// Nobody can say whether it was written; `true` when it was.
        Unheard(bool),
        /// The thread ends after it was written.
        Died,
    }

    impl Faulty {
        fn new() -> Arc<Self> {
            let (writes, write, unreadable, beside) = Default::default();
            let records = Folder::new("faulty-commits", &[]);
            let disk = crate::composition::test_system_disk(records.0.join("file-commits.json"));
            Arc::new(Self { _records: records, disk, writes, write, unreadable, beside })
        }

        fn disk(self: &Arc<Self>) -> FolderDisk {
            FolderDisk { files: self.clone(), store: self.clone(), git: Arc::clone(&self.disk.git) }
        }

        fn next_write(&self, fault: Fault) {
            *self.write.lock().unwrap() = Some(fault);
        }
    }

    impl FolderFilesPort for Faulty {
        fn list(
            &self,
            root: &CanonicalDirectory,
            expanded: &BTreeSet<String>,
            limits: &TreeLimits,
        ) -> Result<Vec<TreeRow>, FileFailure> {
            self.disk.files.list(root, expanded, limits)
        }

        fn place(&self, root: &CanonicalDirectory, path: &str) -> Result<String, FileFailure> {
            self.disk.files.place(root, path)
        }

        fn real(&self, root: &CanonicalDirectory, path: &str) -> Result<PathBuf, FileFailure> {
            self.disk.files.real(root, path)
        }

        fn read(&self, root: &CanonicalDirectory, path: &str) -> Result<Vec<u8>, FileFailure> {
            let unreadable = self.unreadable.load(Ordering::SeqCst);
            if unreadable { Err(FileFailure::Device) } else { self.disk.files.read(root, path) }
        }
    }

    impl FileReplacePort for Faulty {
        fn beside(&self, _: &CanonicalDirectory) -> KeptBeside {
            self.beside.lock().unwrap().clone()
        }

        fn replace(
            &self,
            root: &CanonicalDirectory,
            place: &str,
            expected: Option<&[u8]>,
            bytes: &[u8],
        ) -> Result<(), MutationFailure<FileFailure>> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            let written = || self.disk.store.replace(root, place, expected, bytes);
            let fault = self.write.lock().unwrap().take();
            match fault {
                None => written(),
                Some(Fault::Refused(failure)) => Err(MutationFailure::definite(failure)),
                Some(Fault::Unheard(arrives)) => {
                    arrives.then(written).transpose()?;
                    self.unreadable.store(true, Ordering::SeqCst);
                    let cause = AmbiguousCause::DurabilityUnconfirmed;
                    Err(MutationFailure::Ambiguous { correlation_id: place.to_owned(), cause })
                }
                Some(Fault::Died) => {
                    written()?;
                    panic!("the worker ends here");
                }
            }
        }
    }

    /// A window on `folder` that is driven by what it draws, and types in a file of it.
    struct Editing<'a> {
        folder: &'a Folder,
        host: DesktopHost,
        window: WindowId,
        rt: Runtime<WindowShell>,
    }

    impl<'a> Editing<'a> {
        fn new(folder: &'a Folder, disk: Option<FolderDisk>) -> Self {
            Self::as_high_as(3200.0, folder, disk)
        }

        fn as_high_as(height: f32, folder: &'a Folder, disk: Option<FolderDisk>) -> Self {
            let host = real_host(Some(folder), |environment| environment.workspace_disk = disk);
            Self::in_a_window(height, folder, host)
        }

        /// One more window on the same folder.
        fn beside(other: &Self) -> Self {
            Self::in_a_window(3200.0, other.folder, other.host.clone())
        }

        fn in_a_window(height: f32, folder: &'a Folder, host: DesktopHost) -> Self {
            let shell = host.open_window(Surface::Workspace);
            let window = shell.window();
            let mut rt = shell.headless((1280.0, height), Env::new(false, 2.0));
            draw(&mut rt);
            Self { folder, host, window, rt }
        }

        fn open(&mut self, path: &str) {
            open_row(&mut self.rt, self.window, path);
        }

        /// Presses `words` in the menu of the file that is open.
        fn press_entry(&mut self, words: Message) {
            press_entry(&mut self.rt, feature_workspace::FILE_MENU_KEY, words);
        }

        /// Opens `path` and adds " mine" to its first line.
        fn edit(&mut self, path: &str) {
            self.open(path);
            self.press_entry(Message::WorkspaceFileEdit);
            type_text(&mut self.rt, " mine");
        }

        fn press(&mut self, key: &str) {
            press(&mut self.rt, key);
        }

        /// Somebody else does something in the folder.
        fn outside(&self, script: &str) {
            run_tool("/bin/sh", &["-c", script], &self.folder.0);
        }

        /// The one reason that is drawn, with the text of the edit that is still there.
        #[track_caller]
        fn stays_for(
            &self,
            reason: Message,
            status: feature_workspace::AutoSaveStatus,
        ) -> feature_workspace::DraftView {
            assert_eq!(said(&self.host, self.window), [reason.key()]);
            let page = props(&self.host, self.window);
            assert_eq!((page.typed.as_str(), page.auto_save), ("one mine", status), "what was typed is still there");
            page.draft.unwrap()
        }

        /// The edit ended and the file holds `text`, which the preview shows.
        #[track_caller]
        fn holds(&self, path: &str, text: &str) {
            let page = props(&self.host, self.window);
            assert_eq!((said(&self.host, self.window), page.draft), (Vec::new(), None));
            assert_eq!((self.folder.read(path).as_str(), page.typed.as_str()), (text, ""));
            assert_eq!(shown_text(&self.host, self.window).as_deref(), Some(text));
        }
    }

    const FAILED: feature_workspace::AutoSaveStatus = feature_workspace::AutoSaveStatus::Failed;

    #[test]
    fn a_file_changed_elsewhere_shows_both_versions_and_the_user_takes_one_knowingly() {
        let folder = Folder::new("changed", &[("a.txt", "one\n"), ("b.txt", "one\n")]);
        let mut page = Editing::new(&folder, None);
        page.edit("a.txt");
        page.outside("printf 'theirs\\n' >a.txt");
        page.press("workspace/file-save");
        let changed = Message::WorkspaceFileChangedOutside;
        let versions = |draft: feature_workspace::DraftView| -> Vec<String> {
            draft.diff.into_iter().flat_map(|part| part.lines).map(|line| line.text).collect()
        };
        assert_eq!(versions(page.stays_for(changed, FAILED)), ["theirs", "one mine"], "both are there to compare");
        assert_eq!(folder.read("a.txt"), "theirs\n");
        assert_eq!(page.rt.find("workspace/file-save"), None, "nothing offers what was refused");

        // Only the version the page showed is written over, not one that came after it.
        page.outside("printf 'theirs again\\n' >a.txt");
        page.press("workspace/file-overwrite");
        assert_eq!(versions(page.stays_for(changed, FAILED)), ["theirs again", "one mine"]);
        assert_eq!(folder.read("a.txt"), "theirs again\n");
        page.press("workspace/file-overwrite");
        page.holds("a.txt", "one mine\n");

        // The other way out: the version on the disk.
        page.edit("b.txt");
        page.outside("printf 'theirs\\n' >b.txt");
        page.press("workspace/file-save");
        page.stays_for(changed, FAILED);
        page.press("workspace/file-discard");
        page.holds("b.txt", "theirs\n");
    }

    /// What another program wrote while a save was cut off or taken back lies beside the file. Its page says where from
    /// the first look on, and that of another file does not. After a save that went in while a program had the file open
    /// it says that it was saved, and where what that writes from then on is.
    #[test]
    fn the_page_of_a_file_says_where_a_version_of_somebody_else_lies() {
        let folder = Folder::new("beside", &[("a.txt", "one\n"), ("b.txt", "b\n")]);
        let faulty = Faulty::new();
        let lie = |places: &[&str]| {
            let version = |place: &&str| KeptVersion { place: (*place).to_owned(), as_what: KeptAs::Conflict };
            let places = places.iter().map(version).collect();
            *faulty.beside.lock().unwrap() = KeptBeside::from([(String::from("a.txt"), places)]);
        };
        lie(&[".codepuppy-stage-1"]);
        let mut page = Editing::new(&folder, Some(faulty.disk()));
        page.open("a.txt");
        assert_eq!(props(&page.host, page.window).beside, [".codepuppy-stage-1"]);
        let mut other = Editing::beside(&page);
        other.open("b.txt");
        assert_eq!(props(&other.host, other.window).beside, [""; 0]);

        // Others were first once more, and the save leaves another one.
        page.press_entry(Message::WorkspaceFileEdit);
        type_text(&mut page.rt, " mine");
        faulty.next_write(Fault::Refused(FileFailure::Changed));
        lie(&[".codepuppy-stage-1", ".codepuppy-stage-2"]);
        page.press("workspace/file-save");
        let shown = props(&page.host, page.window);
        assert_eq!(shown.beside, [".codepuppy-stage-1", ".codepuppy-stage-2"]);
        assert_eq!(shown.draft.unwrap().problem.unwrap().message, Message::WorkspaceFileChangedOutside);
        assert_eq!(said(&page.host, page.window), [""; 0], "it is said once, with the places");

        // The disk of this computer, whose system knows which program has a file open.
        let folder = Folder::new("still-open", &[("a.txt", "one\n")]);
        let waits = "exec 3>>a.txt && echo open && read -r more && echo \"$more\" >&3 && echo written";
        let mut program = ManagedChild::spawn(&ProcessSpec::new("/bin/sh", &folder.0).arg("-c").arg(waits)).unwrap();
        let (mut asks, says) = (program.take_stdin().unwrap(), program.take_stdout().unwrap());
        let mut says = std::io::BufRead::lines(std::io::BufReader::new(says));
        assert_eq!(says.next().unwrap().unwrap(), "open");
        let mut page = Editing::new(&folder, None);
        page.edit("a.txt");
        page.press("workspace/file-save");
        page.holds("a.txt", "one mine\n");
        std::io::Write::write_all(&mut asks, b"more\n").unwrap();
        assert_eq!(says.next().unwrap().unwrap(), "written");
        let shown = props(&page.host, page.window);
        let [words] = shown.still_open.as_slice() else { panic!("{:?}", shown.still_open) };
        let sentence = codepuppy_ui::I18nCatalog::new(Locale::default()).text(Message::WorkspaceFileStillOpen);
        let place = words.strip_prefix(sentence.strip_suffix("{}").unwrap()).unwrap();
        assert_eq!((folder.read(place).as_str(), shown.beside.len()), ("one\nmore\n", 0));
    }

    /// Whoever saves over somebody else's version has seen all that goes with it, however far below what they typed.
    #[test]
    fn a_long_file_changed_elsewhere_shows_every_place_that_differs() {
        let lines: String = (2..300).map(|line| format!("line {line}\n")).collect();
        let folder = Folder::new("changed-long", &[("a.txt", &format!("one\n{lines}last\n"))]);
        let mut page = Editing::as_high_as(16_000.0, &folder, None);
        page.edit("a.txt");
        page.outside("sed -i '' 's/^last$/theirs/' a.txt");
        page.press("workspace/file-save");
        page.stays_for(Message::WorkspaceFileChangedOutside, FAILED);
        let drawn = |page: &Editing, words: &str| {
            let elements = page.rt.elements();
            elements
                .iter()
                .any(|info| info.key.as_deref() != Some(FOLDER_INPUT_KEY) && info.text.as_deref() == Some(words))
        };
        for words in ["one", "one mine", "theirs", "last"] {
            assert!(drawn(&page, words), "{words}");
        }
        for (words, near) in
            [("line 2", true), ("line 4", true), ("line 299", true), ("line 100", false), ("line 200", false)]
        {
            assert_eq!(drawn(&page, words), near, "{words} did not change");
        }

        // What is there now is no text: it says so, and both ways out are there.
        page.outside("printf 'theirs\\0' >a.txt");
        page.press("workspace/file-overwrite");
        let draft = page.stays_for(Message::WorkspaceFileChangedOutside, FAILED);
        assert!(draft.incomparable && draft.diff.is_empty());
        assert!(page.rt.find("workspace/draft-incomparable").is_some());
        page.press("workspace/file-overwrite");
        page.holds("a.txt", &format!("one mine\n{lines}last\n"));
    }

    #[test]
    fn a_file_nobody_may_write_keeps_the_edit_until_it_may_be_written() {
        let folder = Folder::new("closed", &[("a.txt", "one\n")]);
        let mut page = Editing::new(&folder, None);
        page.edit("a.txt");
        page.outside("chmod 444 a.txt");
        page.press("workspace/file-save");
        page.stays_for(Message::WorkspaceFileNoPermission, FAILED);
        assert_eq!(folder.read("a.txt"), "one\n");
        page.outside("chmod 640 a.txt");
        page.press("workspace/file-save");
        page.holds("a.txt", "one mine\n");
        assert_eq!(run_tool("/usr/bin/stat", &["-f", "%Lp", "a.txt"], &folder.0).trim(), "640");

        // One that cannot be read says the same and is not opened.
        page.outside("chmod 000 a.txt");
        page.press_entry(Message::WorkspaceFileEdit);
        assert_eq!(said(&page.host, page.window), [Message::WorkspaceFileNoPermission.key()]);
        page.outside("chmod 640 a.txt");
        page.press_entry(Message::WorkspaceFileEdit);
        assert!(props(&page.host, page.window).draft.is_some() && said(&page.host, page.window).is_empty());
    }

    #[test]
    fn a_file_that_is_gone_is_created_again_or_let_go_and_its_edit_is_found_again() {
        let folder = Folder::new("gone", &[("sub/a.txt", "one\n"), ("b.txt", "one\n")]);
        let mut page = Editing::new(&folder, None);
        choose(&mut page.rt, page.window, feature_workspace::FILES_KEY, 0);
        page.edit("sub/a.txt");
        page.outside("rm -r sub");
        // The engine reports it before the user saves: the edit stays where it is.
        let file = folder.0.join("sub/a.txt").to_string_lossy().into_owned();
        let report = FolderChange { event: String::from("evt_1"), directory: folder.directory(), file };
        assert!(page.host.folder_changed(&report));
        draw(&mut page.rt);
        assert_eq!(props(&page.host, page.window).typed, "one mine");
        page.press("workspace/file-save");
        let gone = Message::WorkspaceFileGone;
        page.stays_for(gone, FAILED);
        assert!(!folder.0.join("sub").exists(), "nothing is created unasked");

        // The user looks at something else and comes back to it. The folder it was in is gone too, and says so.
        page.press(WorkspaceTab::Files.key());
        assert_eq!(props(&page.host, page.window).files, feature_workspace::FilesState::Failed);
        choose(&mut page.rt, page.window, feature_workspace::WAY_KEY, 0);
        page.open("b.txt");
        assert_eq!((props(&page.host, page.window).draft, props(&page.host, page.window).typed.as_str()), (None, ""));
        page.press_entry(Message::WorkspaceFilePrevious);
        let row = line_row(&page.host, page.window, "one mine");
        choose(&mut page.rt, page.window, feature_workspace::DRAFT_KEY, row);
        page.stays_for(gone, FAILED);
        page.press("workspace/file-overwrite");
        page.holds("sub/a.txt", "one mine\n");

        page.edit("b.txt");
        page.outside("rm b.txt");
        page.press("workspace/file-save");
        page.stays_for(gone, FAILED);
        page.press("workspace/file-discard");
        assert_eq!(
            (said(&page.host, page.window), page_state(&page.host, page.window)),
            (Vec::new(), PreviewPaneState::Empty)
        );
        assert!(!folder.0.join("b.txt").exists());
    }

    #[test]
    fn a_disk_that_refuses_a_save_says_what_is_in_the_way_and_the_next_one_works() {
        let folder = Folder::new("refused", &[("a.txt", "one\n")]);
        let faulty = Faulty::new();
        let mut page = Editing::new(&folder, Some(faulty.disk()));
        page.edit("a.txt");
        for (failure, reason) in
            [(FileFailure::Full, Message::WorkspaceDiskFull), (FileFailure::Device, Message::WorkspaceDiskFailed)]
        {
            faulty.next_write(Fault::Refused(failure));
            page.press("workspace/file-save");
            page.stays_for(reason, FAILED);
            assert_eq!(folder.read("a.txt"), "one\n");
        }
        page.press("workspace/file-save");
        page.holds("a.txt", "one mine\n");
        assert_eq!(faulty.writes.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_save_nobody_confirmed_is_looked_up_and_never_written_twice() {
        for arrives in [true, false] {
            let folder = Folder::new("unheard", &[("a.txt", "one\n")]);
            let faulty = Faulty::new();
            let mut page = Editing::new(&folder, Some(faulty.disk()));
            page.edit("a.txt");
            faulty.next_write(Fault::Unheard(arrives));
            page.press("workspace/file-save");
            let unconfirmed = feature_workspace::AutoSaveStatus::Unconfirmed;
            for _ in 0..2 {
                let draft = page.stays_for(Message::WorkspaceFileUnconfirmed, unconfirmed);
                assert_eq!(draft.problem.unwrap().step, feature_workspace::DraftStep::LookUp);
                assert_eq!(faulty.writes.load(Ordering::SeqCst), 1);
                page.press("workspace/file-save");
            }
            faulty.unreadable.store(false, Ordering::SeqCst);
            page.press("workspace/file-save");
            assert_eq!(faulty.writes.load(Ordering::SeqCst), 1, "looking it up writes nothing");
            if !arrives {
                // It is known now that it never arrived, so it may be sent again.
                page.stays_for(Message::WorkspaceDiskFailed, FAILED);
                assert_eq!(folder.read("a.txt"), "one\n");
                page.press("workspace/file-save");
                assert_eq!(faulty.writes.load(Ordering::SeqCst), 2);
            }
            page.holds("a.txt", "one mine\n");
        }
    }

    #[test]
    fn a_save_whose_worker_ended_is_not_said_to_have_failed() {
        let folder = Folder::new("died", &[("a.txt", "one\n")]);
        let faulty = Faulty::new();
        let mut page = Editing::new(&folder, Some(faulty.disk()));
        page.edit("a.txt");
        faulty.next_write(Fault::Died);
        page.press("workspace/file-save");
        let shown = props(&page.host, page.window);
        assert_eq!(shown.typed, "one mine");
        assert_eq!(shown.draft.unwrap().problem.unwrap().message, Message::WorkspaceFileUnconfirmed);
        assert_eq!(folder.read("a.txt"), "one mine\n", "it was written before");
        // Another worker looks it up, and finds it.
        page.press("workspace/file-save");
        page.holds("a.txt", "one mine\n");
        assert_eq!(faulty.writes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_save_that_fails_while_the_window_shows_something_else_is_said_there() {
        let folder = Folder::new("elsewhere", &[("a.txt", "one\n"), ("b.txt", "b\n")]);
        let mut page = Editing::new(&folder, None);
        page.edit("a.txt");
        page.outside("printf 'theirs\\n' >a.txt");
        let (host, window) = (page.host.clone(), page.window);
        host.workspace_action(window, WorkspaceAction::SaveFile { path: String::from("a.txt") }).unwrap();
        host.workspace_action(window, WorkspaceAction::OpenFile { path: String::from("b.txt") }).unwrap();
        draw(&mut page.rt);
        assert_eq!(said(&host, window), [Message::WorkspaceFileChangedOutside.key()], "in the status bar");
        page.press_entry(Message::WorkspaceFilePrevious);
        let row = line_row(&host, window, "one mine");
        choose(&mut page.rt, window, feature_workspace::DRAFT_KEY, row);
        page.stays_for(Message::WorkspaceFileChangedOutside, FAILED);
    }

    #[test]
    fn a_save_that_ends_after_its_window_went_elsewhere_is_seen_by_the_others_that_show_the_file() {
        let folder = Folder::new("left", &[("a.txt", "one\n")]);
        let next = Folder::new("left-for", &[("b.txt", "b\n")]);
        let mut page = Editing::new(&folder, None);
        let (host, window) = (page.host.clone(), page.window);
        let other = host.open_window(Surface::Workspace).window();
        settle(&host);
        host.workspace_action(other, WorkspaceAction::OpenFile { path: String::from("a.txt") }).unwrap();
        page.edit("a.txt");
        host.workspace_action(window, WorkspaceAction::SaveFile { path: String::from("a.txt") }).unwrap();
        {
            let mut core = host.core.borrow_mut();
            let (workspace, directory) = core.workspace.attach(&next.directory(), window, true).unwrap();
            core.enter_chat(window, workspace, directory, None);
        }
        settle(&host);
        assert_eq!(host.chat(window).unwrap().directory, next.directory());
        assert_eq!(folder.read("a.txt"), "one mine\n");
        assert_eq!(shown_text(&host, other).as_deref(), Some("one mine\n"));
    }

    /// Two windows, one of which closes with a file that is not saved. Nobody is asked anything.
    #[test]
    fn what_was_typed_in_a_window_that_closed_is_there_again_when_the_file_is_opened() {
        let folder = Folder::new("closed-window", &[("a.txt", "one\n"), ("b.txt", "b\n")]);
        let faulty = Faulty::new();
        let mut page = Editing::new(&folder, Some(faulty.disk()));
        let host = page.host.clone();
        page.edit("a.txt");
        let mut other = Editing::beside(&page);
        // The last word is not drawn any more.
        assert!(host.handle_ime(page.window, &Ime::Commit(String::from(" too")), Some(FOLDER_INPUT_KEY)));
        host.close_window(page.window);
        draw(&mut other.rt);
        let FilesState::Listed(files) = props(&host, other.window).files else { panic!("the files") };
        let marked: Vec<&str> = files.iter().filter(|file| file.dirty).map(|file| file.path.as_str()).collect();
        assert_eq!((marked, folder.read("a.txt").as_str()), (vec!["a.txt"], "one\n"));
        assert_eq!(said(&host, other.window), [""; 0]);
        other.open("b.txt");
        assert!(props(&host, other.window).draft.is_none());
        other.open("a.txt");
        let row = line_row(&host, other.window, "one mine too");
        choose(&mut other.rt, other.window, feature_workspace::DRAFT_KEY, row);
        type_text(&mut other.rt, " still");
        other.press("workspace/file-save");
        other.holds("a.txt", "one mine too still\n");

        // It closes while a save is on its way that the disk refuses.
        let mut page = Editing::beside(&other);
        page.edit("b.txt");
        faulty.next_write(Fault::Refused(FileFailure::Full));
        host.workspace_action(page.window, WorkspaceAction::SaveFile { path: String::from("b.txt") }).unwrap();
        host.close_window(page.window);
        draw(&mut other.rt);
        other.open("b.txt");
        let draft = props(&host, other.window).draft.unwrap();
        assert_eq!((draft.changed, draft.problem.unwrap().message), (true, Message::WorkspaceDiskFull));
        other.press("workspace/file-save");
        other.holds("b.txt", "b mine\n");
    }

    /// The application ends with a file that is not saved: the user quits, or it is killed. Nobody is asked anything,
    /// and in the next run the text is there again as what it is, not saved.
    #[test]
    fn what_was_typed_in_a_file_and_not_saved_is_there_in_the_next_run() {
        for (is_killed, order) in
            [(false, StartOrder::AfterFirstFrame), (true, StartOrder::AfterFirstFrame), (true, StartOrder::default())]
        {
            let data = Arc::new(Folder::new("unsaved-data", &[]));
            let folder = Folder::new("unsaved", &[("a.txt", "one\ntwo\n"), ("b.txt", "b\n")]);
            let start = || {
                let host = host_over(&data, Some(&folder), |environment| environment.start = order);
                Editing::in_a_window(3200.0, &folder, host)
            };
            let marked = |page: &Editing| {
                let FilesState::Listed(files) = props(&page.host, page.window).files else { panic!("the files") };
                files.into_iter().filter(|file| file.dirty).map(|file| file.path).collect::<Vec<_>>()
            };
            let mut page = start();
            page.edit("a.txt");
            if !is_killed {
                // The last word is not drawn any more.
                let word = Ime::Commit(String::from(" too"));
                assert!(page.host.handle_ime(page.window, &word, Some(FOLDER_INPUT_KEY)));
                page.host.shutdown(Duration::from_secs(10));
            }
            let typed = if is_killed { "one mine" } else { "one mine too" };
            drop(page);

            let mut page = start();
            draw(&mut page.rt);
            assert_eq!((marked(&page), folder.read("a.txt").as_str()), (vec!["a.txt".to_owned()], "one\ntwo\n"));
            page.open("b.txt");
            assert!(props(&page.host, page.window).draft.is_none());
            page.open("a.txt");
            let draft = props(&page.host, page.window).draft.unwrap();
            let lines: Vec<&str> = draft.lines.iter().map(|(_, text)| text.as_str()).collect();
            assert_eq!((lines, draft.changed, draft.problem.is_none()), (vec![typed, "two"], true, true));
            assert_eq!(said(&page.host, page.window), [""; 0]);
            // It was not looked at to the end, and the application ends once more. Somebody else wrote there since.
            drop(page);
            run_tool("/bin/sh", &["-c", "printf 'theirs\\n' >a.txt"], &folder.0);
            let mut page = start();
            draw(&mut page.rt);
            page.open("a.txt");
            page.press("workspace/file-save");
            assert_eq!(folder.read("a.txt"), "theirs\n");
            assert_eq!(said(&page.host, page.window), [Message::WorkspaceFileChangedOutside.key()]);
            page.press("workspace/file-overwrite");
            page.holds("a.txt", &format!("{typed}\ntwo\n"));
            drop(page);

            let mut page = start();
            draw(&mut page.rt);
            assert_eq!(marked(&page), [""; 0], "it is saved");
        }
    }

    /// The document of what was not saved is closed as the application starts, by another program that has it just then.
    /// What is typed costs none of what it holds, whether it can be read in that run or in a later one.
    #[test]
    fn what_is_typed_while_the_unsaved_texts_cannot_be_read_costs_none_of_them() {
        for (is_open_again, order) in [
            (true, StartOrder::AfterFirstFrame),
            (false, StartOrder::AfterFirstFrame),
            (true, StartOrder::default()),
            (false, StartOrder::default()),
        ] {
            let data = Arc::new(Folder::new("unsaved-closed-data", &[]));
            let folder = Folder::new("unsaved-closed", &[("a.txt", "one\n"), ("b.txt", "b\n")]);
            let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_798_085_106_000)));
            let start = || {
                let host = host_over(&data, Some(&folder), |environment| {
                    environment.start = order;
                    environment.clock = clock.clone();
                });
                let mut page = Editing::in_a_window(3200.0, &folder, host);
                draw(&mut page.rt);
                page
            };
            let kept = data.0.join("root/state/unsaved-files.json");
            let allow = |mode: &str| run_tool("/bin/chmod", &[mode, kept.to_str().unwrap()], Path::new("/"));
            let typed = |page: &mut Editing, path: &str| {
                page.open(path);
                props(&page.host, page.window).draft.map(|draft| draft.lines[0].1.clone())
            };

            let mut page = start();
            page.edit("a.txt");
            page.host.shutdown(LONG);
            drop(page);

            allow("000");
            let mut page = start();
            assert_eq!(typed(&mut page, "a.txt"), None, "nobody can say what was typed here");
            page.edit("b.txt");
            if is_open_again {
                allow("600");
                clock.advance_millis(5_000);
                draw(&mut page.rt);
                assert_eq!(typed(&mut page, "a.txt").as_deref(), Some("one mine"), "{order:?}");
            }
            page.host.shutdown(LONG);
            drop(page);
            allow("600");
            let in_state = |script: &str| run_tool("/bin/sh", &["-c", script], &data.0.join("root/state"));
            in_state("mkdir ../../aside && cp unsaved-files* ../../aside");

            for again in ["the next run", "the run after that"] {
                let mut page = start();
                let found = ["a.txt", "b.txt"].map(|path| typed(&mut page, path).unwrap_or_default());
                assert_eq!(found, ["one mine", "b mine"], "{again}, read again before: {is_open_again}, {order:?}");
                page.host.shutdown(LONG);
            }
            // As if the next run had ended before it had removed what it made one document of. What is given up then is
            // in no other one.
            in_state("for file in ../../aside/*; do [ -e \"${file##*/}\" ] || cp \"$file\" .; done");
            let mut page = start();
            assert_eq!(typed(&mut page, "b.txt").as_deref(), Some("b mine"));
            page.press("workspace/file-discard");
            page.host.shutdown(LONG);
            drop(page);
            let mut page = start();
            let found = ["a.txt", "b.txt"].map(|path| typed(&mut page, path).unwrap_or_default());
            assert_eq!(found, ["one mine", ""], "given up once, read again before: {is_open_again}, {order:?}");
            page.host.shutdown(LONG);
            assert_eq!((folder.read("a.txt").as_str(), folder.read("b.txt").as_str()), ("one\n", "b\n"));
        }
    }

    /// The disk has no room for the last write, whose answer is still on its way as the user quits, and has some again by
    /// then. What was typed is written once more behind that answer.
    #[test]
    fn what_the_disk_had_no_room_for_a_moment_ago_is_written_as_the_user_quits() {
        /// The disk, which is full for so many more files, and the documents it was to take.
        #[derive(Default)]
        struct Full(AtomicUsize, Mutex<Vec<String>>);

        impl codepuppy_storage::WriteHardening for Full {
            fn restrict_to_owner(&self, path: &Path) -> std::io::Result<()> {
                let is_full = self.0.try_update(Ordering::SeqCst, Ordering::SeqCst, |files| files.checked_sub(1));
                let name = path.file_name().unwrap().to_string_lossy();
                self.1.lock().unwrap().push(name.split(".json").next().unwrap().to_owned());
                match is_full {
                    Ok(_) => Err(std::io::ErrorKind::StorageFull.into()),
                    Err(_) => codepuppy_platform::restrict_file_to_owner(path),
                }
            }

            fn sync_directory(&self, directory: &Path) -> std::io::Result<()> {
                codepuppy_platform::sync_directory(directory)
            }
        }

        let data = Arc::new(Folder::new("full-data", &[]));
        let folder = Folder::new("full", &[("a.txt", "one\n")]);
        let disk = Arc::new(Full::default());
        let start = || {
            let mut composition = composed(&data);
            composition.unsent_texts = codepuppy_storage::UnsentTextsFileStore::new(&composition.layout, disk.clone());
            composition.unsaved_files = codepuppy_storage::UnsavedFilesStore::new(&composition.layout, disk.clone());
            let mut page = Editing::in_a_window(3200.0, &folder, host_of(composition, &data, Some(&folder), |_| {}));
            draw(&mut page.rt);
            page
        };
        let mut page = start();
        page.edit("a.txt");
        // That is on the disk before it is full: no write is on its way that the next one would wait for.
        draw(&mut page.rt);
        disk.1.lock().unwrap().clear();
        disk.0.store(2, Ordering::SeqCst);
        assert!(page.host.handle_ime(page.window, &Ime::Commit(String::from(" too")), Some(FOLDER_INPUT_KEY)));
        let typed = feature_conversation::FeatureAction::EditDraft(String::from("not sent yet"));
        page.host.conversation_action(page.window, typed).unwrap();
        page.host.poll_background();
        page.host.shutdown(LONG);
        assert_eq!(disk.1.lock().unwrap()[..2], [".drafts", ".unsaved-files"], "it had no room for either of them");
        drop(page);

        let mut page = start();
        page.open("a.txt");
        let line = props(&page.host, page.window).draft.map(|draft| draft.lines[0].1.clone());
        let found = (line.as_deref(), page.host.draft(page.window));
        assert_eq!(found, (Some("one mine too"), String::from("not sent yet")));
    }

    #[test]
    fn a_folder_that_cannot_be_listed_says_whether_it_is_gone_or_closed_to_the_user() {
        let folder = Folder::new("unlisted", &[("a.txt", "one\n")]);
        let mut page = Editing::new(&folder, None);
        page.outside("chmod 000 .");
        page.press("workspace/tab-files");
        assert_eq!(said(&page.host, page.window), [Message::WorkspaceAuthorizationRequired.key()]);
        run_tool("/bin/chmod", &["755", folder.0.to_str().unwrap()], Path::new("/"));
        let moved = folder.0.with_extension("moved");
        run_tool("/bin/mv", &[folder.0.to_str().unwrap(), moved.to_str().unwrap()], Path::new("/"));
        page.press("workspace/tab-files");
        assert_eq!(said(&page.host, page.window), [Message::WorkspaceFolderMissing.key()]);
        run_tool("/bin/mv", &[moved.to_str().unwrap(), folder.0.to_str().unwrap()], Path::new("/"));
        page.press("workspace/tab-files");
        assert_eq!((said(&page.host, page.window), files(&page.host, page.window)), (Vec::new(), vec!["a.txt".into()]));
    }

    #[test]
    fn a_text_of_any_size_is_edited_and_saved_whole() {
        let folder = Folder::new("large", &[]);
        let lines = 400_000;
        let make = format!("yes 'a line of text' | head -n {lines} >log.txt");
        run_tool("/bin/sh", &["-c", &make], &folder.0);
        let host = real_host(Some(&folder), |_| {});
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);
        let act = |action: WorkspaceAction| {
            host.record_intent_result(window, host.workspace_action(window, action));
            settle(&host);
            assert_eq!(host.job_error(window), None);
        };
        let log = || String::from("log.txt");
        act(WorkspaceAction::OpenFile { path: log() });
        act(WorkspaceAction::EditFile { path: log() });
        assert_eq!(props(&host, window).draft.unwrap().line_count, lines);
        act(WorkspaceAction::EditLine { path: log(), index: lines - 1 });
        host.core.borrow_mut().own::<WorkspaceScope>().type_in_workspace(window, String::from("the end"));
        act(WorkspaceAction::SaveFile { path: log() });
        assert_eq!(
            props(&host, window).auto_save,
            feature_workspace::AutoSaveStatus::Saved,
            "saving a >4 MiB text file must show Saved"
        );
        let saved = folder.read("log.txt");
        assert!(saved.len() > 4 * 1024 * 1024 && saved.starts_with("a line of text\n"));
        assert!(saved.ends_with("a line of text\nthe end\n"));
        assert_eq!(saved.lines().count(), lines);
        // Modifying past the 4 MiB preview excerpt must clear Saved when reloaded.
        run_tool("/bin/sh", &["-c", "printf 'outside\\n' >> log.txt"], &folder.0);
        act(WorkspaceAction::OpenFile { path: String::from("log.txt") });
        assert_eq!(
            props(&host, window).auto_save,
            feature_workspace::AutoSaveStatus::Off,
            "external change past 4 MiB must clear Saved"
        );
    }

    #[test]
    fn a_file_outside_the_folder_or_of_version_control_is_never_written() {
        let outside = Folder::new("outside", &[("secret.txt", "outside\n")]);
        let folder = Folder::repository("inside", &[("a.txt", "a\n")]);
        let target = outside.0.join("secret.txt");
        run_tool("/bin/ln", &["-s", target.to_str().unwrap(), "link.txt"], &folder.0);
        // A name that says nothing of it, inside the folder.
        run_tool("/bin/ln", &["-s", ".git/config", "settings.txt"], &folder.0);
        let directory = folder.directory();
        let disk = crate::composition::test_system_disk(outside.0.join("commits.json"));
        let refused = |path: &str, base: &str, protected: &ProtectedRoots| {
            let key = DraftKey { directory: directory.clone(), path: path.to_owned() };
            let draft = FileDraft::open(base.as_bytes().to_vec()).unwrap();
            let mut work = WindowWork { drafts: [(key.clone(), draft)].into(), ..WindowWork::default() };
            work.drafts.get_mut(&key).unwrap().type_line("changed");
            let closes = |place: &CanonicalDirectory| protected.closes(place);
            match disk.save(&work.start_save(&key, true).unwrap(), &closes) {
                SaveOutcome::Refused(error) => error,
                other => panic!("{path}: {other:?}"),
            }
        };
        let open = ProtectedRoots::new(Vec::new());
        let config = folder.read(".git/config");
        for path in [".git/config", ".git/HEAD", ".GIT/config", "src/../.git/config", "settings.txt"] {
            assert_eq!(refused(path, &folder.read(path), &open), FileError::Protected, "{path}");
        }
        for path in ["link.txt", "../outside", "/etc/hosts", ""] {
            assert_eq!(refused(path, "outside\n", &open), FileError::NotInFolder, "{path}");
        }
        let data_root = ProtectedRoots::new(vec![directory.clone()]);
        assert_eq!(refused("a.txt", "a\n", &data_root), FileError::Protected);
        assert_eq!((outside.read("secret.txt").as_str(), folder.read("a.txt").as_str()), ("outside\n", "a\n"));
        assert_eq!(folder.read(".git/config"), config);
    }

    #[test]
    fn what_the_engine_reports_of_a_folder_is_on_its_page_until_its_last_window_leaves() {
        let folder = Folder::repository("watched", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
        let host = real_host(Some(&folder), |_| {});
        let window = host.open_window(Surface::Workspace).window();
        let other = host.open_window(Surface::Workspace).window();
        settle(&host);
        let report = |event: &str, file: &str| {
            let file = folder.0.join(file).to_string_lossy().into_owned();
            host.folder_changed(&FolderChange { event: event.to_owned(), directory: folder.directory(), file })
        };
        host.workspace_action(window, WorkspaceAction::OpenFile { path: String::from("a.txt") }).unwrap();
        settle(&host);
        assert_eq!(host.viewed_folders_due(), [folder.directory()]);
        assert!(host.viewed_folders_due().is_empty(), "told once, and again in five minutes");

        folder.put("a.txt", "a changed\n");
        folder.put("new.txt", "new\n");
        assert!(report("evt_1", "a.txt") && report("evt_2", "new.txt"));
        assert!(!report("evt_2", "new.txt"), "a report that is repeated asks for nothing");
        settle(&host);
        assert_eq!(files(&host, window), ["a.txt", "b.txt", "new.txt"]);
        assert_eq!(changes(&host, window), ["a.txt", "new.txt"], "without opening the changes first");
        assert_eq!(shown_text(&host, window).as_deref(), Some("a changed\n"));

        // Another page or tab is not leaving: what came meanwhile is there on return.
        for window in [window, other] {
            host.set_surface(window, Surface::Settings);
        }
        folder.remove("new.txt");
        assert!(report("evt_3", "new.txt"));
        settle(&host);
        host.set_surface(window, Surface::Workspace);
        settle(&host);
        assert_eq!(files(&host, window), ["a.txt", "b.txt"]);

        host.close_window(window);
        assert!(report("evt_4", "a.txt"), "the other window still has the folder open");
        host.close_window(other);
        assert!(!report("evt_5", "a.txt"), "nobody is told of a folder no window has open");
        assert!(host.viewed_folders_due().is_empty());
    }

    /// Grants the files of one folder under the digest recorded for them.
    struct Recorded {
        root: CanonicalDirectory,
        digest: codepuppy_contracts::primitives::Sha256Digest,
    }

    impl codepuppy_preview::Ports for Recorded {
        fn authorise(
            &self,
            resource: &PreviewResourceRef,
            fence: &EpochFence,
        ) -> Result<codepuppy_preview::AuthorisedResource, codepuppy_preview::DomainError> {
            let PreviewResourceRef::WorkspaceFile { relative_path, .. } = resource else {
                return Err(codepuppy_preview::DomainError::NotAuthorised);
            };
            Ok(codepuppy_preview::AuthorisedResource {
                fence: fence.clone(),
                location: Some(codepuppy_preview::ResolvedLocation {
                    root: self.root.clone(),
                    real_path: format!("{}/{relative_path}", self.root.as_str()),
                }),
                plan: codepuppy_preview::ReadPlan::Bytes {
                    facts: codepuppy_preview::ContentFacts { name: relative_path.clone(), ..Default::default() },
                    integrity: codepuppy_preview::ExpectedIntegrity {
                        total_bytes: None,
                        final_digest: Some(self.digest),
                        chunk_digests: Vec::new(),
                    },
                },
            })
        }
    }

    #[test]
    fn bytes_that_are_not_the_recorded_ones_are_never_shown() {
        let folder = Folder::new("digest", &[("report.md", "the report")]);
        let authority =
            Recorded { root: folder.directory(), digest: codepuppy_platform::crypto::sha256(b"the report") };
        let host = real_host(Some(&folder), |environment| {
            environment.preview_authority = Some(Arc::new(authority));
            environment.preview_reader = Some(Arc::new(codepuppy_platform::PlatformPreviewReader::default()));
        });
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 1800.0), Env::new(false, 2.0));
        draw(&mut rt);
        choose(&mut rt, window, feature_workspace::FILES_KEY, 0);
        let verified = page_state(&host, window);
        assert!(matches!(verified, PreviewPaneState::Ready { integrity: Some(IntegrityBadge::Verified), .. }));

        // The same length, one byte changed.
        folder.put("report.md", "the rep0rt");
        choose(&mut rt, window, feature_workspace::FILES_KEY, 0);
        assert_eq!(page_state(&host, window), PreviewPaneState::IntegrityMismatch);
        let drawn = format!("{:?}", host.page(window).unwrap());
        assert!(drawn.contains(Message::WorkspaceIntegrityMismatch.key()));
        assert!(!drawn.contains("the rep0rt") && !drawn.contains("the report"), "{drawn}");
    }

    /// The system's terminals with a plain shell: the user's own shell would run and write their files.
    struct PlainShells(codepuppy_platform::pty::SystemPtySupervisor);

    impl PtySupervisor for PlainShells {
        fn open(&self, lease: &ResourceLease, spec: &PtySessionSpec) -> Result<PtySessionHandle, PtyError> {
            let env = vec![(OsString::from("PATH"), OsString::from("/usr/bin:/bin"))];
            self.0.open(lease, &PtySessionSpec { program: "/bin/sh".into(), args: Vec::new(), env, ..spec.clone() })
        }
        fn write(&self, session: PtySessionHandle, input: &[u8]) -> Result<(), PtyError> {
            self.0.write(session, input)
        }
        fn resize(&self, session: PtySessionHandle, size: PtySize) -> Result<(), PtyError> {
            self.0.resize(session, size)
        }
        fn takes_size(&self, session: PtySessionHandle) -> bool {
            self.0.takes_size(session)
        }
        fn take_output(&self, session: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError> {
            self.0.take_output(session)
        }
        fn release(&self, session: PtySessionHandle, grace: Duration) -> Result<(), PtyError> {
            self.0.release(session, grace)
        }
        fn shutdown(&self, deadline: Instant) -> usize {
            self.0.shutdown(deadline)
        }
    }

    /// Types `line` and the return key in the terminal of `window`, under its tab.
    fn type_in_terminal(host: &DesktopHost, window: WindowId, line: &str) {
        host.workspace_action(window, WorkspaceAction::SelectTab(WorkspaceTab::Terminal)).unwrap();
        for key in [Key::Text(line.to_owned()), Key::Enter] {
            let event = KeyEvent { key, mods: Mods::NONE };
            assert!(host.key_in_terminal(window, &event, Some(feature_workspace::TERMINAL_SCREEN_KEY)));
        }
    }

    /// What the terminal `window` shows has on its screen.
    fn screen_of(host: &DesktopHost, window: WindowId) -> String {
        props(host, window).terminal.map(|shown| shown.view.text()).unwrap_or_default()
    }

    /// Types `line` in the terminal `window` shows and polls until `answer` finds something on its screen.
    /// The terminal shows the typed line too, so an answer has to be told from the question.
    fn answered<T>(host: &DesktopHost, window: WindowId, line: &str, answer: impl Fn(&str) -> Option<T>) -> T {
        type_in_terminal(host, window, line);
        let deadline = Instant::now() + LONG;
        loop {
            host.poll_background();
            let text = screen_of(host, window);
            if let Some(answer) = answer(&text) {
                return answer;
            }
            assert!(Instant::now() < deadline, "no answer to {line:?} in {text:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn ask(host: &DesktopHost, window: WindowId, line: &str, answer: &str) {
        assert!(!line.contains(answer));
        answered(host, window, line, |text| text.contains(answer).then_some(()));
    }

    fn process_of(host: &DesktopHost, window: WindowId) -> u32 {
        answered(host, window, "echo pid=$$.", |text| {
            text.lines().find_map(|line| line.strip_prefix("pid=")?.strip_suffix('.')?.parse().ok())
        })
    }

    fn runs(process: u32) -> bool {
        let state = run_tool("/bin/ps", &["-p", &process.to_string(), "-o", "stat="], &std::env::temp_dir());
        !state.trim().is_empty() && !state.trim().starts_with('Z')
    }

    #[test]
    fn each_window_keeps_its_own_terminal_whatever_the_other_closes_or_opens() {
        if codepuppy_platform::host_target() != codepuppy_platform::HostTarget::MacOs {
            return;
        }
        let (folder, elsewhere) = (Folder::new("terminals", &[]), Folder::new("terminals-elsewhere", &[]));
        let host = real_host(Some(&folder), |environment| {
            let shells = PlainShells(codepuppy_platform::pty::SystemPtySupervisor::new(|_| Ok(Default::default())));
            environment.pty = Some(Arc::new(shells));
        });
        let open = || {
            let window = host.open_window(Surface::Workspace).window();
            has_room(&host, window);
            host.workspace_intent(window, UiIntent::Command(feature_workspace::NEW_TERMINAL_COMMAND)).unwrap();
            host.flush_background();
            assert_eq!(props(&host, window).terminals.len(), 1, "a window sees no terminal of another");
            assert!(props(&host, window).terminals[0].running);
            window
        };
        let (first, second, third) = (open(), open(), open());
        let [one, two, three] = [first, second, third].map(|window| process_of(&host, window));
        ask(&host, second, "pwd", folder.0.to_str().unwrap());

        // Leaving the page or the tab is not leaving the terminal.
        host.set_surface(first, Surface::Settings);
        host.poll_background();
        host.set_surface(first, Surface::Workspace);
        host.workspace_action(first, WorkspaceAction::SelectTab(WorkspaceTab::Files)).unwrap();
        ask(&host, first, "echo same=$$.", &format!("same={one}."));

        // Another window's terminal can be neither closed nor typed into.
        let foreign = host.window_leases(second).remove(0);
        for action in [
            WorkspaceAction::CloseTerminal { lease: foreign.clone() },
            WorkspaceAction::ActOnTerminal {
                lease: foreign,
                act: codepuppy_ui::TerminalAct::Fits { columns: 9, rows: 9 },
            },
        ] {
            assert_eq!(host.workspace_action(first, action), Err(DomainError::UnknownLease.into()));
        }

        let gone = |process| {
            let deadline = Instant::now() + LONG;
            while runs(process) {
                assert!(Instant::now() < deadline, "{process} still runs");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        host.close_window(first);
        gone(one);
        ask(&host, second, "echo alive=$$.", &format!("alive={two}."));

        // A window that goes to another folder shows none of its terminals there and ends none.
        let path = elsewhere.0.to_str().unwrap().to_owned();
        host.workspace_action(third, WorkspaceAction::OpenDirectory { path }).unwrap();
        host.flush_background();
        assert!(props(&host, third).terminals.is_empty() && host.window_leases(third).len() == 1);
        ask(&host, second, "echo still=$$.", &format!("still={two}."));
        assert!(runs(three));

        // A program that ends by itself leaves its text and a terminal that takes nothing more.
        ask(&host, second, "echo last=$((0+1)).; exit", "last=1.");
        let deadline = Instant::now() + LONG;
        while props(&host, second).terminals[0].running {
            assert!(Instant::now() < deadline);
            host.poll_background();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(props(&host, second).terminals[0].ended && screen_of(&host, second).contains("last=1."));
        host.workspace_intent(second, UiIntent::Command(feature_workspace::NEW_TERMINAL_COMMAND)).unwrap();
        host.flush_background();
        let again = process_of(&host, second);

        host.close_window(second);
        gone(again);
        // The terminal it left in the first folder ends with the window.
        assert!(runs(three));
        host.close_window(third);
        gone(three);
        assert_eq!(host.shutdown(LONG).owned_children_remaining, 0);
        assert!([one, two, three, again].into_iter().all(|process| !runs(process)));
    }

    #[test]
    fn a_window_finds_its_terminal_and_page_as_they_were_when_it_comes_back_to_a_folder() {
        if codepuppy_platform::host_target() != codepuppy_platform::HostTarget::MacOs {
            return;
        }
        let first = Folder::new("back-first", &[("src/one.md", "of the first")]);
        let second = Folder::new("back-second", &[("two.md", "of the second")]);
        let host = real_host(Some(&first), |environment| {
            let shells = PlainShells(codepuppy_platform::pty::SystemPtySupervisor::new(|_| Ok(Default::default())));
            environment.pty = Some(Arc::new(shells));
        });
        let [window, other] = [(); 2].map(|()| host.open_window(Surface::Workspace).window());
        settle(&host);
        let go = |window, folder: &Folder| {
            let path = folder.0.to_str().unwrap().to_owned();
            host.workspace_action(window, WorkspaceAction::OpenDirectory { path }).unwrap();
            settle(&host);
        };
        let act = |action| {
            host.workspace_action(window, action).unwrap();
            settle(&host);
        };
        let type_line = |line: &str| {
            host.core.borrow_mut().own::<WorkspaceScope>().type_in_workspace(window, line.to_owned());
        };
        act(WorkspaceAction::ShowFolder { path: String::from("src") });
        act(WorkspaceAction::OpenFile { path: String::from("src/one.md") });
        act(WorkspaceAction::NewTerminal);
        let process = process_of(&host, window);
        ask(&host, window, "echo before=$((1+1)).", "before=2.");
        // It goes on once a file is there, which is only after the window left.
        type_in_terminal(&host, window, "until [ -e gate ]; do sleep 0.05; done; echo away=$((2+2)).");
        type_line("half a pa");
        let left = props(&host, window);
        let lease = left.selected_terminal.unwrap();

        go(window, &second);
        let there = props(&host, window);
        assert_eq!((there.terminals.len(), there.terminal, there.typed.as_str()), (0, None, ""));
        assert_eq!(files(&host, window), ["two.md"]);
        assert_eq!(page_state(&host, window), PreviewPaneState::Empty);
        act(WorkspaceAction::OpenFile { path: String::from("two.md") });
        // Nobody shows the first folder any more, and what runs there still does and is still heard.
        go(other, &second);
        first.put("gate", "");
        let heard = || host.core.borrow().workspace.service.terminal(lease).unwrap().view.text();
        let deadline = Instant::now() + LONG;
        while !heard().contains("away=4.") {
            assert!(Instant::now() < deadline, "{:?}", heard());
            host.poll_background();
            std::thread::sleep(Duration::from_millis(10));
        }

        go(window, &first);
        let back = props(&host, window);
        assert_eq!((back.terminals, back.selected_terminal), (left.terminals, Some(lease)));
        let output = back.terminal.unwrap().view.text();
        assert!(output.contains("before=2.") && output.contains("away=4."), "{output:?}");
        assert_eq!(back.typed, "half a pa");
        assert_eq!(files(&host, window), ["src/one.md"], "it is in the folder it was in");
        assert_eq!(shown_text(&host, window).as_deref(), Some("of the first"));
        assert_eq!(process_of(&host, window), process, "the same shell answers");
        assert!(props(&host, other).terminals.is_empty(), "the window that stayed has no part in it");

        // Closing the folder ends what the window has there, and keeps nothing of its page.
        act(WorkspaceAction::CloseWorkspace);
        let deadline = Instant::now() + LONG;
        while runs(process) {
            assert!(Instant::now() < deadline, "{process} still runs");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(host.window_leases(window).is_empty());
        go(window, &first);
        let anew = props(&host, window);
        assert_eq!((anew.terminals.len(), anew.terminal, anew.typed.as_str()), (0, None, ""));
        assert_eq!(files(&host, window), ["src", "gate"]);
        assert_eq!(host.shutdown(LONG).owned_children_remaining, 0);
    }

    #[test]
    fn the_report_of_a_run_is_read_from_its_message_and_other_messages_are_not_authorised() {
        let host = real_host(None, |_| {});
        let window = host.open_window(Surface::Automations).window();
        let block = |part: &str| PreviewResourceRef::RichBlock {
            message_id: codepuppy_contracts::entities::MessageId::new("msg_report").unwrap(),
            part_id: codepuppy_contracts::entities::PartId::new(part).unwrap(),
        };
        host.open_preview(window, block("msg_report:text:0")).unwrap();
        assert_eq!(page_state(&host, window), PreviewPaneState::NotAuthorised, "the host holds no such message");

        let text = codepuppy_session::timeline::PartPayload::Text(codepuppy_session::timeline::TextPart {
            text: "# 日报\n完成".into(),
        });
        let message = codepuppy_session::timeline::HistoryMessage {
            id: codepuppy_contracts::entities::MessageId::new("msg_report").unwrap(),
            role: codepuppy_session::timeline::MessageRole::Assistant,
            turn_id: None,
            facts: codepuppy_session::timeline::MessageFacts::default(),
            parts: vec![codepuppy_session::timeline::HistoryPart {
                id: codepuppy_contracts::entities::PartId::new("msg_report:text:0").unwrap(),
                payload: text,
            }],
        };
        let history = codepuppy_session::HistorySnapshot {
            generation: EngineGeneration::new(1),
            seq: codepuppy_session::timeline::EventSeq::new(1),
            messages: vec![message],
            execution: codepuppy_session::timeline::HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: None,
            last_model: None,
        };
        host.core.borrow_mut().history_arrived(SessionId::new("ses_run").unwrap(), history).unwrap();
        host.open_preview(window, block("msg_report:text:0")).unwrap();
        host.flush_background();
        assert_eq!(shown_text(&host, window).as_deref(), Some("# 日报\n完成"));
        let verified = page_state(&host, window);
        assert!(matches!(verified, PreviewPaneState::Ready { integrity: Some(IntegrityBadge::Verified), .. }));
        host.open_preview(window, block("msg_report:text:1")).unwrap();
        assert_eq!(page_state(&host, window), PreviewPaneState::NotAuthorised);
    }

    #[test]
    fn a_document_or_image_opened_from_the_page_shows_what_it_says() {
        let folder = Folder::new("shown", &[("drawing.svg", "<svg viewBox='0 0 30 20'><title>架构图</title></svg>")]);
        // Real files of real producers; the README next to them tells which.
        let samples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/codepuppy-preview/samples/");
        let sample = |name: &str| format!("{samples}{name}");
        let real = [
            "python-docx.docx",
            "textutil.docx",
            "openpyxl.xlsx",
            "xlsxwriter.xlsx",
            "python-pptx.pptx",
            "quartz.pdf",
            "reportlab.pdf",
            "pillow.png",
        ];
        for name in real {
            run_tool("/bin/cp", &[&sample(name), "."], &folder.0);
        }
        let host = real_host(Some(&folder), |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 2400.0), Env::new(false, 2.0));
        draw(&mut rt);
        let expected = [
            (
                "python-docx.docx",
                "workspace/preview-pages",
                "━━ 1 ━━\n\n季度计划\n────────\n\nFirst bold & plain text\twith a tab",
            ),
            ("python-docx.docx", "workspace/preview-pages", "Name │ Amount\n甲   │ 12\n"),
            ("python-docx.docx", "workspace/preview-pages", "━━ 2 ━━\n\nOn the second page"),
            ("textutil.docx", "workspace/preview-pages", "会议纪要\nAgreed & signed.\n第二段"),
            (
                "openpyxl.xlsx",
                "workspace/preview-pages",
                "━━ 1 · 预算 ━━\n\nItem     │ Cost\n电脑 <1> │ 1299.5 │  │ TRUE\n",
            ),
            (
                "python-pptx.pptx",
                "workspace/preview-pages",
                "━━ 2 · Agenda ━━\n\nFirst point\nSecond point\n\nleft │ right",
            ),
            ("openpyxl.xlsx", "workspace/preview-pages", "━━ 2 · Second ━━\n\n │ alone"),
            ("xlsxwriter.xlsx", "workspace/preview-pages", "Region     │ Total\n华东       │ 42\n"),
            ("quartz.pdf", "workspace/preview-pages", "第二行 with 中文"),
            ("reportlab.pdf", "workspace/preview-pages", "━━ 2 ━━\n\nPage two – café"),
            ("pillow.png", feature_workspace::PICTURE_KEY, "image/png · 48 × 32 · "),
            ("drawing.svg", "workspace/preview-image-words", "image/svg+xml · 30 × 20 · "),
            ("drawing.svg", "workspace/preview-image-words", "架构图"),
        ];
        for (name, key, says) in expected {
            open_row(&mut rt, window, name);
            let state = page_state(&host, window);
            assert!(matches!(state, PreviewPaneState::Ready { .. }), "{name}: {state:?}");
            // It is drawn, and what is drawn says it.
            assert!(rt.find(feature_workspace::PREVIEW_SURFACE_KEY).is_some() && rt.find(key).is_some(), "{name}");
            let nodes = rt.accessibility_tree().nodes;
            let says_it = |said: Option<&str>| said.is_some_and(|said| said.contains(says));
            assert!(nodes.iter().any(|(_, node)| says_it(node.value()) || says_it(node.label())), "{name}: {says}");
            // The view that draws the pages or the pixels still gets the verified bytes themselves.
            let current = host.preview_pane(window).unwrap().status;
            let codepuppy_preview::PreviewStatus::Ready(ready) = current else { panic!("{name}") };
            let (digest, length) = ready.content.map(|content| (content.digest, content.byte_len)).unwrap();
            let bytes = host.preview_document(&digest).unwrap();
            assert_eq!((codepuppy_platform::crypto::sha256(&bytes), bytes.len() as u64), (digest, length), "{name}");
        }
        assert_eq!(host.job_error(window), None);
    }

    /// A picture Pillow 12.2.0 wrote as lossless WebP, 20 by 14 pixels of 280 colours; see `image.rs` of the
    /// preview crate.
    const WEBP: &str = "52494646c6000000574542505650384cb90000002f13400310896588e87fe48b100ba63884ce45ff6394c1712349\
        8a940b2f663061fdb7ea98f9fab7ad250b5a6c22c996d2d14afcd105445f12da10702382556cdb4ace79f2f570774f4306a8f13ad185\
        261e414890629a7b9d807e0910d2098c0e0483e98455650b483d1c47849905022035ab3ba09197f38c88b4685b5daed1187bfc7f9ab8\
        00467dfe38c59f8bcf351a678ab80156347e004d2466808182b84d830f2dd00c189855bbb599d6b8ee6f0402a0a1b88cf3cd0000";

    /// The size, the colours and the digest of the picture the page of `window` mounts now.
    fn picture(host: &DesktopHost, window: WindowId) -> Option<((u32, u32), usize, String)> {
        let page = feature_workspace::view(&props(host, window));
        assert_eq!(page.validate(), Ok(()));
        let picture = page.find(feature_workspace::PICTURE_KEY)?;
        let picture = &<&codepuppy_ui::components::PreviewPicture>::try_from(picture).unwrap().picture;
        let colours: BTreeSet<&[u8]> = picture.rgba.chunks(4).collect();
        let digest = codepuppy_platform::crypto::sha256(&picture.rgba).to_hex();
        Some(((picture.width, picture.height), colours.len(), digest))
    }

    #[test]
    fn an_image_is_drawn_with_its_own_pixels_and_a_cut_one_with_none() {
        let folder = Folder::new("pictures", &[("notes.md", "# notes")]);
        let samples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/codepuppy-preview/samples/");
        for name in ["pillow.png", "pillow.jpg", "pillow-rgb.png", "pillow-baseline.jpg", "pillow-progressive.jpg"] {
            run_tool("/bin/cp", &[&format!("{samples}{name}"), "."], &folder.0);
        }
        let write = "printf %s \"$1\" | xxd -r -p >lossless.webp && head -c 300 pillow-rgb.png >cut.png";
        run_tool("/bin/sh", &["-c", write, "sh", WEBP], &folder.0);
        let host = real_host(Some(&folder), |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 2400.0), Env::new(false, 2.0));
        draw(&mut rt);
        // The digests are those of the pixels Pillow reads of the same files.
        let expected = [
            ("pillow.png", (48, 32), 1, "2f0041abc3dd987bf896e66b61838d4826cb1920f7b20d77e376f323131a0cda"),
            ("pillow.jpg", (48, 32), 1, "8d73960a06a44eb2cd17c86ef2f15467c93ba46061646972ab5a83c94342a664"),
            ("pillow-rgb.png", (40, 24), 642, "42d01f2c9086081207f92f432ae26506b1204f700b10a55625bea7e788dc1508"),
            ("pillow-baseline.jpg", (40, 24), 949, "efd4e0039b2c30bb44450b8bf6eb6661e3fd7361e37ac74a666c87e4ef0f4ca4"),
            (
                "pillow-progressive.jpg",
                (40, 24),
                889,
                "ef31c91887c06921b3d550becad879c8a88853919f7fa4cbe75f4925419b88be",
            ),
            ("lossless.webp", (20, 14), 280, "abc8e6735bf7811eaa8b8605ba56c304f726da6014739c44dcd00ea8d13b1327"),
        ];
        let open = |rt: &mut Runtime<WindowShell>, name: &str| {
            open_row(rt, window, name);
        };
        let role = |rt: &Runtime<WindowShell>, key: &str| {
            let nodes = rt.accessibility_tree().nodes;
            nodes.into_iter().find(|(_, node)| node.author_id() == Some(key)).map(|(_, node)| node.role())
        };
        for (name, size, colours, digest) in expected {
            open(&mut rt, name);
            assert_eq!(picture(&host, window), Some((size, colours, digest.to_owned())), "{name}");
            // It is in the drawn page, in its own size.
            assert_eq!(role(&rt, feature_workspace::PICTURE_KEY), Some(codepuppy_ui::host::A11yRole::Image), "{name}");
            let drawn =
                rt.elements().into_iter().find(|info| info.key.as_deref() == Some(feature_workspace::PICTURE_KEY));
            let [_, _, width, height] = drawn.unwrap().rect;
            assert_eq!((width as u32, height as u32), size, "{name}");
        }

        // A cut one says what it is and shows neither its own pixels nor those of the one before.
        open(&mut rt, "cut.png");
        assert_eq!(picture(&host, window), None);
        assert!(rt.find("workspace/preview-picture-failed").is_some());
        assert_eq!(role(&rt, feature_workspace::PICTURE_KEY), None);

        // Pixels that arrive after the window went on are dropped.
        host.workspace_action(window, WorkspaceAction::OpenFile { path: String::from("pillow-rgb.png") }).unwrap();
        while !matches!(page_state(&host, window), PreviewPaneState::Ready { .. }) {
            std::thread::sleep(Duration::from_millis(1));
            host.poll_background();
        }
        open(&mut rt, "notes.md");
        assert_eq!(shown_text(&host, window).as_deref(), Some("# notes"));
        assert_eq!((picture(&host, window), role(&rt, feature_workspace::PICTURE_KEY)), (None, None));
        assert_eq!(host.job_error(window), None);
    }

    /// Grants the files of a folder and one MCP application to the first account until it is told not to.
    struct Granting {
        root: CanonicalDirectory,
        is_revoked: AtomicBool,
    }

    const APP: &str = "view_calendar";

    impl codepuppy_preview::Ports for Granting {
        fn authorise(
            &self,
            resource: &PreviewResourceRef,
            fence: &EpochFence,
        ) -> Result<codepuppy_preview::AuthorisedResource, codepuppy_preview::DomainError> {
            use codepuppy_preview::{AuthorisedResource, ContentFacts, ReadPlan, ResolvedLocation};
            if self.is_revoked.load(Ordering::SeqCst) || fence.account_epoch != AccountEpoch::new(1) {
                return Err(codepuppy_preview::DomainError::NotAuthorised);
            }
            let (location, plan) = match resource {
                PreviewResourceRef::WorkspaceFile { relative_path: path, .. } => {
                    let real_path = format!("{}/{path}", self.root.as_str());
                    let facts = ContentFacts { name: path.clone(), ..ContentFacts::default() };
                    let plan = ReadPlan::Bytes { facts, integrity: Default::default() };
                    (Some(ResolvedLocation { root: self.root.clone(), real_path }), plan)
                }
                PreviewResourceRef::McpAppView { view_id } => (None, ReadPlan::McpApp { view_id: view_id.clone() }),
                _ => return Err(codepuppy_preview::DomainError::NotAuthorised),
            };
            Ok(AuthorisedResource { fence: fence.clone(), location, plan })
        }
    }

    /// A page of the folder and an MCP application, in the views the production backend holds for them.
    #[test]
    fn a_native_view_is_there_only_while_its_page_is_drawn_and_may_be_shown() {
        use codepuppy_contracts::primitives::Redacted;
        use codepuppy_platform::web_surface::{
            BackendOperation, OffscreenCaptureSpec, SurfaceBounds, SurfacePlacement, preview_document_url,
        };
        use codepuppy_platform::{
            ManagedWebSurfaceCarrier, PlatformWebSurfaceBackend, SurfaceSpec, WalletOwner, WebSurfaceCarrier,
            WebSurfaceHandle,
        };
        use codepuppy_preview::{Command, OverlayKind};
        const PAGE: &str = "<!doctype html><h1>报告</h1>";
        let folder = Folder::new("native", &[("report.html", PAGE), ("other.html", "<p>other</p>")]);
        let grants = Arc::new(Granting { root: folder.directory(), is_revoked: AtomicBool::new(false) });
        let granted = Arc::clone(&grants);
        let host = real_host(Some(&folder), |environment| {
            environment.preview_authority = Some(granted);
            environment.preview_reader = Some(Arc::new(codepuppy_platform::PlatformPreviewReader::default()));
        });
        let epoch = AccountEpoch::new(1);
        let backend = PlatformWebSurfaceBackend::new(folder.0.join("Partitions"));
        backend.serve_documents(host.preview_documents());
        let carrier = Arc::new(ManagedWebSurfaceCarrier::new(backend, None, epoch));
        let surfaces = PreviewSurfaces::new(Arc::clone(&carrier));
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 1800.0), Env::new(false, 2.0));
        draw(&mut rt);

        let binding = |view: &McpAppViewId| {
            Some(McpAppBinding {
                view: view.clone(),
                origin_id: String::from("a1"),
                proxy_port: 47011,
                proxy_token: Redacted::new("0123456789abcdef".repeat(4)),
                connect_origins: Vec::new(),
                resource_origins: Vec::new(),
                document: Arc::from(*b"<p>app"),
                proxy: None,
            })
        };
        // What the application does on every frame: poll, draw, and bring the native views along.
        let step = |rt: &mut Runtime<WindowShell>| {
            draw(rt);
            assert_eq!(host.follow_previews(&surfaces, binding), []);
        };
        // Where the page has the region of the view now.
        let region = |rt: &Runtime<WindowShell>| {
            let key = Some(feature_workspace::PREVIEW_SURFACE_KEY);
            let drawn = rt.elements().into_iter().find(|info| info.key.as_deref() == key).unwrap();
            let [x, y, width, height] = drawn.rect.map(f32::round);
            SurfaceBounds { x: x as i32, y: y as i32, width: width as u32, height: height as u32 }
        };
        let attached = |bounds, focused| Some(SurfacePlacement::Attached { bounds, focused });
        let body = |handle| {
            let state = carrier.backend().surface(handle)?;
            Some(String::from_utf8(state.document?.body?.to_vec()).unwrap())
        };
        let open = |rt: &mut Runtime<WindowShell>, path: &str| {
            host.workspace_action(window, WorkspaceAction::OpenFile { path: path.to_owned() }).unwrap();
            step(rt);
        };

        open(&mut rt, "report.html");
        let page = WebSurfaceHandle(1);
        carrier.focus(page).unwrap();
        let on_screen = attached(region(&rt), true);
        assert_eq!((body(page).as_deref(), carrier.placement(page)), (Some(PAGE), on_screen));
        assert!(region(&rt).width > 360 && region(&rt).height > 200, "there is room for a page: {:?}", region(&rt));
        // The window grows, and the view goes where the page has its region then.
        rt.set_viewport((1500.0, 1800.0), 2.0);
        step(&mut rt);
        assert_ne!(attached(region(&rt), true), on_screen);
        assert_eq!(carrier.placement(page), attached(region(&rt), true));
        rt.set_viewport((1280.0, 1800.0), 2.0);
        step(&mut rt);
        assert_eq!(carrier.placement(page), on_screen);

        // On another page of the same window nothing of it covers what is drawn there; it comes back as it was.
        for elsewhere in [Surface::Automations, Surface::Models, Surface::Settings] {
            host.set_surface(window, elsewhere);
            step(&mut rt);
            assert_eq!(carrier.placement(page), Some(SurfacePlacement::Detached), "{elsewhere:?}");
            host.set_surface(window, Surface::Workspace);
            step(&mut rt);
            assert_eq!(carrier.placement(page), on_screen, "back from {elsewhere:?}");
        }
        let overlay = OverlayKind::Modal;
        host.preview_command(Command::OpenOverlay { window, overlay, focus: None }).unwrap();
        step(&mut rt);
        assert_eq!(carrier.placement(page), Some(SurfacePlacement::Detached));
        host.preview_command(Command::CloseOverlay { window, overlay }).unwrap();
        step(&mut rt);
        assert_eq!(carrier.placement(page), on_screen);
        // The editor of the same file takes its place.
        press_entry(&mut rt, feature_workspace::FILE_MENU_KEY, Message::WorkspaceFileEdit);
        step(&mut rt);
        assert_eq!(carrier.placement(page), Some(SurfacePlacement::Detached));
        // Given up, the file is read again and its view comes back.
        press(&mut rt, "workspace/file-discard");
        step(&mut rt);
        assert_eq!((carrier.placement(page), body(page).as_deref()), (on_screen, Some(PAGE)));

        // A capture of the same document off the screen.
        let digest = codepuppy_platform::crypto::sha256(PAGE.as_bytes());
        let spec = OffscreenCaptureSpec {
            css_width: 800,
            css_height: 600,
            device_scale_factor_percent: 200,
            timeout_ms: 1_000,
        };
        let capture = carrier.open_surface(&SurfaceSpec::OffscreenHtmlCapture(spec), epoch).unwrap();
        carrier.navigate(capture, &preview_document_url(&digest)).unwrap();
        let frame = carrier.backend().surface(capture).unwrap().capture.unwrap();
        assert_eq!((frame.document, frame.pixel_width, frame.pixel_height), (digest, 1600, 1200));

        // Access is withdrawn: what is shown of it is gone in that very command, before any view follows.
        let is_gone = |why: &str| {
            assert_eq!((body(page), body(capture)), (None, None), "{why}");
            assert!(carrier.backend().surface(capture).is_none_or(|state| state.capture.is_none()), "{why}");
            let refused = Err(WebSurfaceError::Backend(BackendOperation::Load));
            assert_eq!(carrier.navigate(capture, &preview_document_url(&digest)), refused, "{why}");
        };
        grants.is_revoked.store(true, Ordering::SeqCst);
        host.preview_command(Command::Reauthorise).unwrap();
        is_gone("withdrawn");
        step(&mut rt);
        assert!(carrier.backend().surface(page).is_none(), "and its view is destroyed");
        assert_eq!(page_state(&host, window), PreviewPaneState::NotAuthorised);

        // An MCP application takes the place, in its own shell.
        grants.is_revoked.store(false, Ordering::SeqCst);
        let view_id = McpAppViewId::new(APP).unwrap();
        host.open_preview(window, PreviewResourceRef::McpAppView { view_id }).unwrap();
        step(&mut rt);
        let app = WebSurfaceHandle(3);
        assert!(body(app).unwrap().contains(r#"<iframe src="codepuppy-mcp-app://app-a1/""#));
        assert!(matches!(carrier.placement(app), Some(SurfacePlacement::Attached { .. })));
        host.set_surface(window, Surface::Automations);
        step(&mut rt);
        assert_eq!(carrier.placement(app), Some(SurfacePlacement::Detached));
        host.set_surface(window, Surface::Workspace);

        // The folder is closed with a page of it open.
        open(&mut rt, "other.html");
        let other = WebSurfaceHandle(4);
        assert!(carrier.backend().surface(app).is_none(), "one view per window");
        assert_eq!(body(other).as_deref(), Some("<p>other</p>"));
        host.workspace_action(window, WorkspaceAction::CloseWorkspace).unwrap();
        assert_eq!(body(other), None, "in the same moment");
        step(&mut rt);
        assert!(carrier.backend().surface(other).is_none());

        // The account changes with a page open: the carrier hears of it first and nothing waits for the pane.
        host.workspace_action(window, WorkspaceAction::OpenDirectory { path: folder.directory().as_str().into() })
            .unwrap();
        step(&mut rt);
        open(&mut rt, "report.html");
        let last = WebSurfaceHandle(5);
        assert_eq!(body(last).as_deref(), Some(PAGE));
        let report = carrier.begin_account_epoch(AccountEpoch::new(2), WalletOwner::Nobody);
        assert_eq!((report.closed, report.failures), (vec![capture, last], Vec::new()));
        assert!(carrier.backend().surface(last).is_none());
        let engine_generation = host.preview_pane(window).unwrap().fence.engine_generation;
        host.preview_command(Command::FenceChanged { account_epoch: AccountEpoch::new(2), engine_generation }).unwrap();
        step(&mut rt);
        assert_eq!(page_state(&host, window), PreviewPaneState::NotAuthorised);
        assert_eq!(host.preview_document(&digest), None);

        // A closed window leaves no view either.
        host.close_window(window);
        assert_eq!(host.follow_previews(&surfaces, binding), []);
        assert_eq!(carrier.close(last), Err(WebSurfaceError::AlreadyClosed));
    }

    /// The views the windows of a test are on. Nobody opens them.
    #[derive(Default)]
    struct AskedViews(Mutex<Vec<String>>);

    impl ConnectorAppsPort for AskedViews {
        fn wakes(&self, _: Box<dyn Fn() + Send + Sync>) {}
        fn take_news(&self) -> bool {
            false
        }
        fn told(&self, _: EngineGeneration, _: codepuppy_engine::connector_runtime::ConnectorNews) {}
        fn tasks_of(&self, _: &SessionId) -> Vec<codepuppy_engine::connector_runtime::ConnectorTask> {
            Vec::new()
        }
        fn icon(&self, _: &CanonicalDirectory, _: &str, _: &str, _: bool) -> Option<codepuppy_preview::Picture> {
            None
        }
        fn end_task(&self, _: &str) {}
        fn show_views(&self, shown: &[ShownView]) {
            *self.0.lock().unwrap() = shown.iter().map(|shown| shown.view.as_str().to_owned()).collect();
        }
        fn view(&self, _: &McpAppViewId) -> Option<codepuppy_preview::ConnectorView> {
            None
        }
        fn is_known_to_be_blocked(&self, _: &McpAppViewId) {}
        fn open_again(&self, _: &McpAppViewId) {}
    }

    /// The view of a call that ended opens beside its chat by itself, once, and takes the place of nothing the user is
    /// at: another page of the window and a file they edit there keep theirs, and it comes after them. It ends with its
    /// chat, and a chat the user comes back to opens none.
    #[test]
    fn the_view_of_a_call_opens_once_when_there_is_room_for_it_and_ends_with_its_chat() {
        use codepuppy_contracts::entities::{
            CanonicalToolId, ConnectorCallRef, ConnectorViewRef, PartId, RiskClassification, ToolAuthority,
            ToolLocation, ToolOrigin,
        };
        use codepuppy_session::timeline::{EventSeq, LiveEvent, MessageRole, PartPayload, Span, TimelineEvent};
        use codepuppy_session::tool_display::{CallFacts, ReportedToolCall, ToolCallStatus};

        let folder = Folder::new("views", &[("notes.md", "one\n")]);
        let asked = Arc::new(AskedViews::default());
        let apps = Arc::clone(&asked);
        let host = real_host(Some(&folder), |environment| {
            environment.connector_apps = Some(apps);
            environment.preview_reader = Some(Arc::new(codepuppy_platform::PlatformPreviewReader::default()));
        });
        let shell = host.open_window(Surface::Conversation);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 1800.0), Env::new(false, 2.0));
        let chat = |id: &str| SessionId::new(id).unwrap();
        host.open_chat_session(window, Some(chat("ses_1"))).unwrap();
        draw(&mut rt);
        let shown = || asked.0.lock().unwrap().clone();
        let view_of = |call: &str| format!("{}|ses_1/{call}", window.get());

        let (message_id, mut seq) = (MessageId::new("msg_1").unwrap(), 0);
        let mut says = |event| {
            seq += 1;
            let generation = host.core.borrow().server.generation();
            host.session_live_event(chat("ses_1"), LiveEvent { generation, seq: EventSeq::new(seq), event });
        };
        let message = message_id.clone();
        says(TimelineEvent::MessageStarted { message_id: message, role: MessageRole::Assistant, turn_id: None });
        let mut ends = |call: &str| {
            let of_it = ConnectorCallRef {
                call_id: call.to_owned(),
                connector: String::from("standin"),
                tool: String::from("chart"),
                view: Some(ConnectorViewRef {
                    server_key: String::from("key"),
                    resource_uri: String::from("ui://stand-in/chart"),
                }),
            };
            let now = Some(host.core.borrow().kernel.clock.now_utc());
            let facts = CallFacts {
                time: Span { began: now, ended: now },
                connector_calls: Some(Box::new(vec![of_it])),
                ..CallFacts::default()
            };
            says(TimelineEvent::PartUpserted {
                message_id: message_id.clone(),
                part_id: PartId::new(format!("tool:{call}")).unwrap(),
                part: PartPayload::ToolCall(Box::new(ReportedToolCall {
                    canonical_id: CanonicalToolId::new("mcp:standin:chart").unwrap(),
                    origin: ToolOrigin::Mcp,
                    claimed_authority: ToolAuthority::NotAsserted,
                    location: ToolLocation::Local,
                    risk: RiskClassification::Mid,
                    status: ToolCallStatus::Completed,
                    title: String::from("chart"),
                    summary: String::new(),
                    facts,
                })),
            });
        };

        host.set_surface(window, Surface::Settings);
        ends("call_1");
        draw(&mut rt);
        assert_eq!(shown(), [] as [String; 0], "the user is on another page");
        host.set_surface(window, Surface::Conversation);
        draw(&mut rt);
        assert_eq!(shown(), [view_of("call_1")]);
        assert!(host.shows(window, Surface::Conversation) && host.shows(window, Surface::Workspace), "beside the chat");
        host.workspace_action(window, WorkspaceAction::ClosePreview).unwrap();
        draw(&mut rt);
        assert_eq!(shown(), [] as [String; 0], "the user closed it");

        host.workspace_action(window, WorkspaceAction::OpenFile { path: String::from("notes.md") }).unwrap();
        draw(&mut rt);
        press_entry(&mut rt, feature_workspace::FILE_MENU_KEY, Message::WorkspaceFileEdit);
        ends("call_2");
        draw(&mut rt);
        assert_eq!((shown(), props(&host, window).draft.is_some()), (Vec::new(), true), "the user edits there");
        press(&mut rt, "workspace/file-discard");
        draw(&mut rt);
        assert_eq!(shown(), [view_of("call_2")]);

        host.open_chat_session(window, Some(chat("ses_2"))).unwrap();
        draw(&mut rt);
        assert_eq!((shown(), page_state(&host, window)), (Vec::new(), PreviewPaneState::Empty));
        host.open_chat_session(window, Some(chat("ses_1"))).unwrap();
        draw(&mut rt);
        assert_eq!(shown(), [] as [String; 0], "it is an old one now");
        // What the user asks for is there.
        let resource = PreviewResourceRef::McpAppView { view_id: McpAppViewId::new("ses_1/call_1").unwrap() };
        host.open_preview(window, resource).unwrap();
        draw(&mut rt);
        assert_eq!(shown(), [view_of("call_1")]);
    }

    /// Views that show nothing. They lay out documents, but no workbooks, and say when a test wants them to.
    #[derive(Default)]
    struct SilentViews {
        /// The size of the document on screen; `None` without one.
        shown: Mutex<Option<codepuppy_preview::PageZoom>>,
        ended: Mutex<Vec<(WindowId, Sha256Digest, bool)>>,
        opens_none: AtomicBool,
        /// How often there was no view any more.
        closed: AtomicUsize,
    }

    impl PreviewViewsPort for SilentViews {
        fn serve_documents(&self, _: Arc<dyn PreviewDocumentSource>) {}

        fn laid_out_formats(&self) -> Vec<codepuppy_preview::PageFormat> {
            use codepuppy_preview::{MediaFormat, OfficeFormat, PageFormat};
            let office = [OfficeFormat::Docx, OfficeFormat::Pptx, OfficeFormat::Pdf].map(PageFormat::Office);
            office.into_iter().chain([PageFormat::Media(MediaFormat::Mp4)]).collect()
        }

        fn layouts_ended(&self) -> Vec<(WindowId, Sha256Digest, bool)> {
            std::mem::take(&mut *self.ended.lock().unwrap())
        }

        fn follow_panes(&self, panes: &codepuppy_preview::Snapshot) -> Vec<(WindowId, WebSurfaceError)> {
            let placed = panes.panes.iter().find_map(|pane| Some((pane.window, pane.native.placement.as_ref()?)));
            let was =
                std::mem::replace(&mut *self.shown.lock().unwrap(), placed.as_ref().map(|(_, native)| native.zoom));
            if was.is_some() && placed.is_none() {
                self.closed.fetch_add(1, Ordering::SeqCst);
            }
            let fails = self.opens_none.load(Ordering::SeqCst);
            let failure = WebSurfaceError::Backend(codepuppy_platform::web_surface::BackendOperation::Create);
            placed.into_iter().filter(|_| fails).map(|(window, _)| (window, failure.clone())).collect()
        }

        fn draw_in(&self, _: WindowId, _: &dyn ViewContainer) {}
    }

    #[test]
    fn a_document_stands_as_large_as_the_user_wants_and_is_read_as_text_when_it_cannot_be_laid_out() {
        use codepuppy_preview::PageZoom;
        const LAYING_OUT: &str = "workspace/preview-laying-out";
        let folder = Folder::new("laid-out", &[("notes.md", "# notes")]);
        let samples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/codepuppy-preview/samples/");
        for name in ["python-docx.docx", "textutil.docx", "openpyxl.xlsx"] {
            run_tool("/bin/cp", &[&format!("{samples}{name}"), "."], &folder.0);
        }
        let views = Arc::new(SilentViews::default());
        let ours = Arc::clone(&views);
        let host = real_host(Some(&folder), |environment| {
            environment.preview_views = Some(ours);
            environment.preview_reader = Some(Arc::new(codepuppy_platform::PlatformPreviewReader::default()));
        });
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 2400.0), Env::new(false, 2.0));
        draw(&mut rt);
        let open = |rt: &mut Runtime<WindowShell>, name: &str| {
            open_row(rt, window, name);
        };
        let ends = |rt: &mut Runtime<WindowShell>, is_drawn: bool| {
            let document = host.preview_pane(window).unwrap().laying_out.unwrap();
            views.ended.lock().unwrap().push((window, document, is_drawn));
            draw(rt);
        };
        let shown = || *views.shown.lock().unwrap();
        // The page says that the text stands in for the document.
        let said = codepuppy_ui::I18nCatalog::new(Locale::default()).text(Message::WorkspacePreviewNotLaidOut);
        let stands_in = |rt: &Runtime<WindowShell>| rt.elements().iter().any(|info| info.text.as_deref() == Some(said));

        open(&mut rt, "python-docx.docx");
        // Its place is known once it was drawn.
        draw(&mut rt);
        assert_eq!(page_state(&host, window), ready_document(PreviewBodyView::NativeSurface));
        assert_eq!(shown(), Some(PageZoom::FitWidth));
        assert!(rt.find(LAYING_OUT).is_some(), "the page says what it waits for");
        ends(&mut rt, true);
        assert!(rt.find(LAYING_OUT).is_none());
        press_entry(&mut rt, feature_workspace::FILE_MENU_KEY, Message::WorkspacePreviewZoomIn);
        draw(&mut rt);
        assert_eq!(shown(), Some(PageZoom::Percent(110)));
        press_entry(&mut rt, feature_workspace::FILE_MENU_KEY, Message::WorkspacePreviewZoomActual);
        press_entry(&mut rt, feature_workspace::FILE_MENU_KEY, Message::WorkspacePreviewZoomOut);
        draw(&mut rt);
        assert_eq!(shown(), Some(PageZoom::Percent(90)));
        assert_eq!(props(&host, window).preview.zoom.unwrap().percent, Some(90));
        press_entry(&mut rt, feature_workspace::FILE_MENU_KEY, Message::WorkspacePreviewZoomFit);
        draw(&mut rt);
        assert_eq!(shown(), Some(PageZoom::FitWidth));

        // The next one cannot be laid out: what it says is read instead, and the page says why.
        open(&mut rt, "textutil.docx");
        ends(&mut rt, false);
        assert!(rt.find("workspace/preview-pages").is_some() && stands_in(&rt));
        assert!(rt.find("workspace/preview-zoom").is_none() && shown().is_none());
        // Neither can one no view opens for.
        views.opens_none.store(true, Ordering::SeqCst);
        open(&mut rt, "python-docx.docx");
        draw(&mut rt);
        assert!(rt.find("workspace/preview-pages").is_some() && stands_in(&rt));
        // What the views do not lay out at all is read as text without a word about it.
        open(&mut rt, "openpyxl.xlsx");
        assert!(rt.find("workspace/preview-pages").is_some() && !stands_in(&rt));
    }

    /// An office program that draws what a test gives it, when it does.
    struct OfficeProgram {
        makes: Mutex<std::sync::mpsc::Receiver<Option<Vec<u8>>>>,
        asked: Mutex<Vec<codepuppy_preview::SlidesJob>>,
        stopped: Mutex<Vec<codepuppy_preview::PreviewRequestId>>,
    }

    impl codepuppy_preview::SlidesPort for OfficeProgram {
        fn draw(&self, job: &codepuppy_preview::SlidesJob) -> Option<codepuppy_preview::DrawnSlides> {
            self.asked.lock().unwrap().push(job.clone());
            self.makes.lock().unwrap().recv().unwrap().and_then(codepuppy_preview::DrawnSlides::of)
        }

        fn stop(&self, request: codepuppy_preview::PreviewRequestId) {
            self.stopped.lock().unwrap().push(request);
        }
    }

    /// Whoever opens a presentation sees it at once, and as the office program draws it as soon as it did. It is drawn
    /// apart from everything else, for nobody who has gone on, and that it could not be is no news.
    #[test]
    fn a_presentation_is_shown_as_the_office_program_draws_it_once_it_did() {
        use codepuppy_preview::{NativeTarget, OfficeFormat, PageFormat, PageZoom};
        const LAYING_OUT: &str = "workspace/preview-laying-out";
        let folder = Folder::new("slides", &[("notes.md", "# notes")]);
        let deck = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/codepuppy-preview/samples/python-pptx.pptx");
        run_tool("/bin/cp", &[deck, "deck.pptx"], &folder.0);
        let (views, (made, makes)) = (Arc::new(SilentViews::default()), std::sync::mpsc::channel());
        let office =
            Arc::new(OfficeProgram { makes: Mutex::new(makes), asked: Mutex::default(), stopped: Mutex::default() });
        let (ours, draws) = (Arc::clone(&views), Arc::clone(&office));
        let host = real_host(Some(&folder), |environment| {
            environment.preview_views = Some(ours);
            environment.slides = Some(draws);
            environment.preview_reader = Some(Arc::new(codepuppy_platform::PlatformPreviewReader::default()));
        });
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 1000.0), Env::new(false, 2.0));
        draw(&mut rt);
        let until = |rt: &mut Runtime<WindowShell>, what: &str, is_so: &dyn Fn(&Runtime<WindowShell>) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !is_so(rt) {
                assert!(Instant::now() < deadline, "{what}");
                draw(rt);
            }
        };
        let shown = || match host.preview_pane(window).unwrap().native.placement.map(|placed| placed.target) {
            Some(NativeTarget::Document { digest, format: Some(PageFormat::Office(format)), .. }) => {
                Some((digest, format))
            }
            _ => None,
        };
        let is_asked = |rt: &mut Runtime<WindowShell>, times: usize| {
            until(rt, "the office program is asked", &|_| office.asked.lock().unwrap().len() == times);
            // The place of the view is known once it was drawn.
            draw(rt);
            office.asked.lock().unwrap().last().unwrap().clone()
        };
        let ends = |rt: &mut Runtime<WindowShell>, document: Sha256Digest| {
            views.ended.lock().unwrap().push((window, document, true));
            draw(rt);
            assert!(rt.find(LAYING_OUT).is_none());
        };
        let slides = PreviewPaneState::Ready {
            format: feature_workspace::PreviewFormat::Office(feature_workspace::OfficeKindView::Pptx),
            integrity: Some(feature_workspace::IntegrityBadge::Unverified),
            body: PreviewBodyView::NativeSurface,
        };
        let bytes = include_bytes!("../../../../crates/codepuppy-preview/samples/python-pptx.pptx");
        let (deck, pages) = (Sha256Digest::hash_bytes(bytes), b"%PDF-1.7 slides".to_vec());
        let drawn = Sha256Digest::hash_bytes(&pages);

        open_row(&mut rt, window, "deck.pptx");
        let job = is_asked(&mut rt, 1);
        assert_eq!((job.source_digest, job.file), (deck, folder.0.canonicalize().unwrap().join("deck.pptx")));
        assert_eq!(shown(), Some((deck, OfficeFormat::Pptx)), "nobody waits for it");
        ends(&mut rt, deck);
        press_entry(&mut rt, feature_workspace::FILE_MENU_KEY, Message::WorkspacePreviewZoomIn);
        draw(&mut rt);
        assert_eq!(*views.shown.lock().unwrap(), Some(PageZoom::Percent(110)));
        made.send(Some(pages)).unwrap();
        until(&mut rt, "it is done", &|_| host.pending_background_jobs() == 0);
        draw(&mut rt);
        assert_eq!(shown(), Some((drawn, OfficeFormat::Pdf)));
        assert_eq!(*views.shown.lock().unwrap(), Some(PageZoom::FitWidth));
        assert!(rt.find(LAYING_OUT).is_some() && host.preview_document(&drawn).is_some());
        ends(&mut rt, drawn);
        assert_eq!(page_state(&host, window), slides);

        // Whoever goes on leaves nobody at work, and other files are read meanwhile.
        open_row(&mut rt, window, "deck.pptx");
        let job = is_asked(&mut rt, 2);
        open_row(&mut rt, window, "notes.md");
        assert_eq!(*office.stopped.lock().unwrap(), [job.request]);
        assert_eq!(shown_text(&host, window).as_deref(), Some("# notes"));
        made.send(Some(b"%PDF-1.7 too late".to_vec())).unwrap();

        // It could not draw them.
        open_row(&mut rt, window, "deck.pptx");
        is_asked(&mut rt, 3);
        ends(&mut rt, deck);
        made.send(None).unwrap();
        until(&mut rt, "it is told", &|_| host.pending_background_jobs() == 0);
        assert_eq!((shown(), page_state(&host, window)), (Some((deck, OfficeFormat::Pptx)), slides));
        assert!(rt.find(LAYING_OUT).is_none());
    }

    /// A film is over once its page or its chat is left, and nothing of it is held. It is there again where the
    /// window comes back to it. What hangs over it, and a chat that begins, leave it alone.
    #[test]
    fn a_film_is_over_when_its_page_or_its_chat_is_left() {
        let folder = Folder::new("film", &[("notes.md", "# notes")]);
        let film = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/samples/platform-sample.mp4");
        run_tool("/bin/cp", &[film, "film.mp4"], &folder.0);
        let digest = Sha256Digest::hash_bytes(include_bytes!("../../../../tests/samples/platform-sample.mp4"));
        let views = Arc::new(SilentViews::default());
        let ours = Arc::clone(&views);
        let host = real_host(Some(&folder), |environment| {
            environment.preview_views = Some(ours);
            environment.preview_reader = Some(Arc::new(codepuppy_platform::PlatformPreviewReader::default()));
        });
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 1000.0), Env::new(false, 2.0));
        draw(&mut rt);
        open_row(&mut rt, window, "film.mp4");
        let seen = |rt: &mut Runtime<WindowShell>| {
            // It is read and has its place after the first of them.
            (0..3).for_each(|_| draw(rt));
            let is_shown = views.shown.lock().unwrap().is_some();
            (is_shown, host.preview_document(&digest).is_some(), views.closed.load(Ordering::SeqCst))
        };
        assert_eq!(seen(&mut rt), (true, true, 0));
        for is_covered in [true, false] {
            host.core.borrow_mut().cover_page(window, is_covered);
            assert_eq!(seen(&mut rt), (true, true, 0), "covered: {is_covered}");
        }
        host.core.borrow_mut().chat_becomes(window, Some(SessionId::new("ses_1").unwrap()));
        assert_eq!(seen(&mut rt), (true, true, 0), "the chat beside it has begun");

        press(&mut rt, WorkspaceTab::Files.key());
        assert_eq!(seen(&mut rt), (false, false, 1), "another page of the rail");
        press(&mut rt, WorkspaceTab::Preview.key());
        assert_eq!(seen(&mut rt), (true, true, 1));
        host.set_surface(window, Surface::Account);
        assert_eq!(seen(&mut rt), (false, false, 2), "another page of the window");
        host.set_surface(window, Surface::Workspace);
        assert_eq!(seen(&mut rt), (true, true, 2));
        host.open_chat_session(window, Some(SessionId::new("ses_2").unwrap())).ok();
        assert_eq!(seen(&mut rt), (true, true, 3), "another chat of the folder: it begins anew");
        host.close_window(window);
        assert_eq!(host.preview_document(&digest), None);
    }

    fn ready_document(body: PreviewBodyView) -> PreviewPaneState {
        PreviewPaneState::Ready {
            format: feature_workspace::PreviewFormat::Office(feature_workspace::OfficeKindView::Docx),
            integrity: Some(feature_workspace::IntegrityBadge::Unverified),
            body,
        }
    }

    #[test]
    fn nothing_of_a_document_or_picture_is_left_once_its_access_is_withdrawn() {
        let folder = Folder::new("withdrawn", &[]);
        let samples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/codepuppy-preview/samples/");
        let shown = [
            ("python-docx.docx", "workspace/preview-pages"),
            ("openpyxl.xlsx", "workspace/preview-pages"),
            ("python-pptx.pptx", "workspace/preview-pages"),
            ("reportlab.pdf", "workspace/preview-pages"),
            ("pillow-rgb.png", feature_workspace::PICTURE_KEY),
        ];
        for (name, _) in shown {
            run_tool("/bin/cp", &[&format!("{samples}{name}"), "."], &folder.0);
        }
        let grants = Arc::new(Granting { root: folder.directory(), is_revoked: AtomicBool::new(false) });
        let granted = Arc::clone(&grants);
        let host = real_host(Some(&folder), |environment| {
            environment.preview_authority = Some(granted);
            environment.preview_reader = Some(Arc::new(codepuppy_platform::PlatformPreviewReader::default()));
        });
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 2400.0), Env::new(false, 2.0));
        draw(&mut rt);
        for (name, key) in shown {
            open_row(&mut rt, window, name);
            assert!(rt.find(key).is_some(), "{name}");
            let ready = host.preview_pane(window).unwrap().status;
            let codepuppy_preview::PreviewStatus::Ready(ready) = ready else { panic!("{name}: {ready:?}") };
            let digest = ready.content.unwrap().digest;
            assert!(host.preview_documents().document(&digest).is_some(), "{name}");

            grants.is_revoked.store(true, Ordering::SeqCst);
            host.preview_command(codepuppy_preview::Command::Reauthorise).unwrap();
            assert!(host.preview_documents().document(&digest).is_none(), "{name}");
            assert_eq!(page_state(&host, window), PreviewPaneState::NotAuthorised, "{name}");
            draw(&mut rt);
            assert!(rt.find(key).is_none() && rt.find(feature_workspace::PREVIEW_SURFACE_KEY).is_none(), "{name}");
            // Opened again, it is refused, though its pages were converted before.
            open_row(&mut rt, window, name);
            assert_eq!(page_state(&host, window), PreviewPaneState::NotAuthorised, "{name}");
            grants.is_revoked.store(false, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_document_left_while_it_is_converted_stays_away_until_the_window_goes_back_to_it() {
        let folder = Folder::new("replaced", &[("notes.md", "# notes")]);
        let samples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/codepuppy-preview/samples/");
        run_tool("/bin/cp", &[&format!("{samples}textutil.docx"), "."], &folder.0);
        let host = real_host(Some(&folder), |_| {});
        let window = host.open_window(Surface::Workspace).window();
        let open = |path: &str| {
            host.workspace_action(window, WorkspaceAction::OpenFile { path: path.to_owned() }).unwrap();
        };
        open("textutil.docx");
        // Its bytes are read; its pages come with a later poll.
        let status = || host.preview_pane(window).unwrap().status;
        while matches!(status(), codepuppy_preview::PreviewStatus::Loading { .. }) {
            std::thread::sleep(Duration::from_millis(1));
            host.poll_background();
        }
        open("notes.md");
        host.flush_background();
        assert_eq!(shown_text(&host, window).as_deref(), Some("# notes"));
        // Going back reads and converts it after all.
        host.workspace_action(window, WorkspaceAction::PreviewBack).unwrap();
        host.flush_background();
        let state = page_state(&host, window);
        let PreviewPaneState::Ready { body: PreviewBodyView::Document { pages, more: false, instead: false }, .. } =
            &state
        else {
            panic!("{state:?}")
        };
        assert_eq!(pages[0].text, "会议纪要\nAgreed & signed.\n第二段");
    }

    #[test]
    fn a_document_nothing_converts_says_so_and_a_page_keeps_its_bytes_for_its_view() {
        let folder = Folder::new("documents", &[("deck.pptx", "slides"), ("page.html", "<h1>page</h1>")]);
        let host = real_host(Some(&folder), |_| {});
        let window = host.open_window(Surface::Workspace).window();
        let open = |path: &str| {
            host.workspace_action(window, WorkspaceAction::OpenFile { path: path.to_owned() }).unwrap();
            host.flush_background();
        };
        open("deck.pptx");
        assert_eq!(page_state(&host, window), PreviewPaneState::NotConverted);
        let digest = codepuppy_platform::crypto::sha256(b"<h1>page</h1>");
        assert_eq!(host.preview_document(&digest), None);
        open("page.html");
        assert_eq!(host.preview_document(&digest).as_deref(), Some(b"<h1>page</h1>".as_slice()));
        host.workspace_action(window, WorkspaceAction::CloseWorkspace).unwrap();
        assert_eq!(host.preview_document(&digest), None, "nothing of a closed folder can be drawn any more");
    }

    #[test]
    fn a_shell_that_starts_after_its_window_closed_is_ended() {
        let (host, terminals) = host(Err(PtyError::UnknownSession), 0);
        terminals.starts.store(true, Ordering::SeqCst);
        let (window, lease) = terminal(&host);
        host.close_window(window);
        // The close found nothing to end. What the start answers arrives only now.
        assert_eq!(terminals.released.lock().unwrap().len(), 1);
        host.flush_background();
        assert_eq!(*terminals.released.lock().unwrap(), [&lease, &lease].map(PtySessionHandle::from));
        assert!(!host.core.borrow().workspace.has_running_terminals());
    }

    #[test]
    fn a_terminal_that_cannot_start_gives_its_lease_back_and_says_so() {
        let (host, _terminals) = host(Ok(()), 0);
        let (window, _) = terminal(&host);
        host.flush_background();
        assert!(host.window_leases(window).is_empty() && props(&host, window).terminals.is_empty());
        assert_eq!(host.job_error(window), Some(DomainError::TerminalNotStarted.into()));
        // What is typed meanwhile goes nowhere: nobody runs it once the page says that nothing started.
        let (window, _) = terminal(&host);
        type_in_terminal(&host, window, "ls");
        host.flush_background();
        assert!(props(&host, window).terminals.is_empty());
        assert_eq!(host.job_error(window), Some(DomainError::TerminalNotStarted.into()));
    }

    /// 3-07: a cut git diff says how many lines are missing.
    #[test]
    fn a_cut_git_diff_names_how_many_lines_are_missing() {
        let folder = Folder::repository("cut-diff", &[("long.txt", "start\n")]);
        let mut content = String::from("start\n");
        for i in 1..2100 {
            content.push_str(&format!("line {i}\n"));
        }
        content.push_str("TAIL_MARKER\n");
        folder.put("long.txt", &content);
        let host = real_host(Some(&folder), |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 2400.0), Env::new(false, 2.0));
        look_at_all(&host, window);
        draw(&mut rt);
        press(&mut rt, &change_button(0, "open"));
        assert_eq!(props(&host, window).changes.listed()[0].additions, Some(2100));
        // 1 context line ("start") + 2100 added lines = 2101 total; DIFF_LINES = 2000 -> 101 omitted.
        let omitted_notice = rt.elements().into_iter().filter_map(|info| info.text).any(|text| text.contains("… +101"));
        assert!(omitted_notice, "cut diff must tell the user how many lines are missing (… +101)");
    }

    /// 3-12: columns cut past MAX_COLUMNS are named to the user just like cut rows are.
    #[test]
    fn a_wide_table_says_that_its_extra_columns_are_not_shown() {
        let header: Vec<String> = (0..205).map(|column| format!("c{column}")).collect();
        let row: Vec<String> = (0..205).map(|column| format!("{column}")).collect();
        let wide = format!("{}\n{}\n", header.join(","), row.join(","));
        let mut wide_tall = format!("{}\n", header.join(","));
        let row_line = format!("{}\n", row.join(","));
        for _ in 0..505 {
            wide_tall.push_str(&row_line);
        }
        let folder = Folder::new("wide-csv", &[("wide.csv", &wide), ("wide_tall.csv", &wide_tall)]);
        let host = real_host(Some(&folder), |_| {});
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);
        let note_of = |path: &str| {
            host.workspace_action(window, WorkspaceAction::OpenFile { path: path.to_owned() }).unwrap();
            host.flush_background();
            let page = feature_workspace::view(&props(&host, window));
            <&codepuppy_ui::components::PreviewFrame>::try_from(
                page.find(feature_workspace::PREVIEW_SURFACE_KEY).unwrap(),
            )
            .unwrap()
            .note
            .clone()
        };
        assert_eq!(note_of("wide.csv"), Some(Message::WorkspacePreviewColumnsCut.into()));
        assert_eq!(note_of("wide_tall.csv"), Some(Message::WorkspacePreviewRowsAndColumnsCut.into()));
    }

    /// 3-11 (part 1): a large plain text file reads no more than is shown instead of rejecting >32 MiB as TooLarge.
    #[test]
    fn a_large_text_file_reads_no_more_than_is_shown() {
        let folder = Folder::new("bounded-read", &[("small.txt", "small\n")]);
        run_tool(
            "/bin/sh",
            &["-c", "dd if=/dev/zero bs=1048576 count=34 2>/dev/null | tr '\\0' 'a' > big.txt"],
            &folder.0,
        );
        let host = real_host(Some(&folder), |_| {});
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);
        host.workspace_action(window, WorkspaceAction::OpenFile { path: String::from("big.txt") }).unwrap();
        host.flush_background();
        let state = page_state(&host, window);
        let PreviewPaneState::Ready { body: PreviewBodyView::Text { text, more: true, .. }, .. } = &state else {
            panic!("34 MiB text file must show bounded excerpt, got: {state:?}");
        };
        assert_eq!(text.len(), codepuppy_preview::MAX_TEXT_PREVIEW_BYTES);
    }

    /// 3-11 (part 2): leaving a preview stops its background reading of remaining chunks.
    #[test]
    fn leaving_a_preview_stops_its_reading() {
        use std::sync::mpsc;

        struct SlowReader {
            chunks_read: AtomicUsize,
            entered: Mutex<Option<mpsc::Sender<()>>>,
            proceed: Mutex<Option<mpsc::Receiver<()>>>,
        }

        impl codepuppy_preview::PreviewReadPort for SlowReader {
            fn read_chunks(
                &self,
                grant: &codepuppy_preview::ReadGrant,
            ) -> Result<Vec<Vec<u8>>, codepuppy_preview::PreviewReadError> {
                self.read_bounded(
                    grant,
                    codepuppy_preview::ReadLimit::Whole,
                    &codepuppy_preview::CancellationToken::new(),
                )?
                .map(|part| part.chunks)
                .ok_or(codepuppy_preview::PreviewReadError::Io)
            }

            fn read_bounded(
                &self,
                grant: &codepuppy_preview::ReadGrant,
                _limit: codepuppy_preview::ReadLimit,
                cancel: &codepuppy_preview::CancellationToken,
            ) -> Result<Option<codepuppy_preview::ReadPart>, codepuppy_preview::PreviewReadError> {
                let is_big = matches!(
                    &grant.resource,
                    PreviewResourceRef::WorkspaceFile { relative_path, .. } if relative_path == "slow.html"
                );
                if !is_big {
                    return Ok(Some(codepuppy_preview::ReadPart {
                        chunks: vec![b"small\n".to_vec()],
                        more: false,
                        ..codepuppy_preview::ReadPart::default()
                    }));
                }
                let mut chunks = Vec::new();
                for index in 0..96 {
                    if cancel.is_cancelled() {
                        return Ok(None);
                    }
                    self.chunks_read.fetch_add(1, Ordering::SeqCst);
                    chunks.push(vec![b'x'; 256 * 1024]);
                    if index == 0 {
                        if let Some(entered) = self.entered.lock().unwrap().take() {
                            let _ = entered.send(());
                        }
                        if let Some(proceed) = self.proceed.lock().unwrap().take() {
                            let _ = proceed.recv_timeout(Duration::from_secs(5));
                        }
                    }
                }
                Ok(Some(codepuppy_preview::ReadPart { chunks, more: false, ..codepuppy_preview::ReadPart::default() }))
            }
        }

        let folder = Folder::new("cancel-read", &[("small.txt", "small\n"), ("slow.html", "<p>slow</p>")]);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (proceed_tx, proceed_rx) = mpsc::channel();
        let reader = Arc::new(SlowReader {
            chunks_read: AtomicUsize::new(0),
            entered: Mutex::new(Some(entered_tx)),
            proceed: Mutex::new(Some(proceed_rx)),
        });
        let reader_ref = Arc::clone(&reader);
        let host = real_host(Some(&folder), |environment| {
            environment.preview_reader = Some(reader_ref);
        });
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);
        host.workspace_action(window, WorkspaceAction::OpenFile { path: String::from("slow.html") }).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(5)).expect("first chunk started");
        // Leave slow.html while it is still reading.
        host.workspace_action(window, WorkspaceAction::OpenFile { path: String::from("small.txt") }).unwrap();
        let _ = proceed_tx.send(());
        host.flush_background();
        assert_eq!(shown_text(&host, window).as_deref(), Some("small\n"));
        assert!(
            reader.chunks_read.load(Ordering::SeqCst) < 96,
            "leaving preview must stop reading remaining chunks, read {}",
            reader.chunks_read.load(Ordering::SeqCst)
        );
    }

    /// 3-03: tree, editor and preview mean the same folder, also when the opened folder is moved and
    /// replaced by a symlink pointing to another folder.
    #[test]
    fn preview_refuses_a_folder_replaced_by_a_symlink_to_another_folder() {
        let folder_a = Folder::new("same-a", &[("report.txt", "from A\n"), ("other.txt", "other A\n")]);
        let folder_b = Folder::new("same-b", &[("report.txt", "from B\n")]);
        run_tool("/bin/ln", &["-s", "report.txt", "inside-link.txt"], &folder_a.0);
        run_tool("/bin/ln", &["-s", folder_b.0.join("report.txt").to_str().unwrap(), "escape-link.txt"], &folder_a.0);
        let host = real_host(Some(&folder_a), |_| {});
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);
        let open = |path: &str| {
            host.workspace_action(window, WorkspaceAction::OpenFile { path: path.to_owned() }).unwrap();
            host.flush_background();
        };
        open("inside-link.txt");
        assert_eq!(shown_text(&host, window).as_deref(), Some("from A\n"), "internal link stays readable");
        open("escape-link.txt");
        assert_eq!(page_state(&host, window), PreviewPaneState::NotAuthorised, "escaping link is refused");
        open("report.txt");
        assert_eq!(shown_text(&host, window).as_deref(), Some("from A\n"));
        open("other.txt");
        assert_eq!(shown_text(&host, window).as_deref(), Some("other A\n"));

        let archived = folder_a.0.with_extension("archived");
        run_tool("/bin/mv", &[folder_a.0.to_str().unwrap(), archived.to_str().unwrap()], Path::new("/"));
        run_tool("/bin/ln", &["-s", folder_b.0.to_str().unwrap(), folder_a.0.to_str().unwrap()], Path::new("/"));

        host.workspace_action(window, WorkspaceAction::PreviewBack).unwrap();
        host.flush_background();
        let state = page_state(&host, window);
        let shown = shown_text(&host, window);

        // Restore original folder path so `Folder::drop` cleans up cleanly.
        run_tool("/bin/rm", &[folder_a.0.to_str().unwrap()], Path::new("/"));
        run_tool("/bin/mv", &[archived.to_str().unwrap(), folder_a.0.to_str().unwrap()], Path::new("/"));

        assert_eq!(shown, None, "preview must never show B's report under A's workspace");
        assert_eq!(state, PreviewPaneState::NotAuthorised);
    }

    /// 3-O3: "saved" belongs to one file and its revision, never leaking to another dirty file or a newer revision.
    #[test]
    fn saved_status_belongs_only_to_the_saved_file_and_its_revision() {
        let folder = Folder::new("saved-scope", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
        let mut page = Editing::new(&folder, None);
        page.edit("b.txt");
        page.edit("a.txt");
        page.press("workspace/file-save");
        page.holds("a.txt", "a mine\n");
        assert_eq!(props(&page.host, page.window).auto_save, feature_workspace::AutoSaveStatus::Saved);

        // Returning to B (which still has unsaved edits) must NOT show A's "Saved" status.
        page.open("b.txt");
        let b_props = props(&page.host, page.window);
        assert!(b_props.draft.as_ref().is_some_and(|draft| draft.changed));
        assert_eq!(b_props.auto_save, feature_workspace::AutoSaveStatus::Off);

        // Back to A at the saved revision: still "Saved"; after external modification & reload: no longer "Saved".
        page.open("a.txt");
        assert_eq!(props(&page.host, page.window).auto_save, feature_workspace::AutoSaveStatus::Saved);
        folder.put("a.txt", "a outside\n");
        page.open("a.txt");
        assert_eq!(shown_text(&page.host, page.window).as_deref(), Some("a outside\n"));
        assert_eq!(props(&page.host, page.window).auto_save, feature_workspace::AutoSaveStatus::Off);
    }

    /// 3-O5: opening a workspace file in preview never resolves paths on the disk synchronously on the frame.
    #[test]
    fn preview_path_resolution_runs_in_the_background_never_on_the_frame() {
        let folder = Folder::new("bg-resolve", &[("present.txt", "hi\n")]);
        let host = real_host(Some(&folder), |_| {});
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);

        // Opening a missing file must enqueue a background job (Loading) rather than stat'ing on the frame.
        host.workspace_action(window, WorkspaceAction::OpenFile { path: String::from("missing.txt") }).unwrap();
        assert!(
            matches!(page_state(&host, window), PreviewPaneState::Loading { .. }),
            "frame must not resolve the path synchronously: {:?}",
            page_state(&host, window)
        );
        assert!(host.pending_background_jobs() > 0, "path resolution must be queued on the background lane");
        host.flush_background();
        assert_eq!(page_state(&host, window), PreviewPaneState::Gone);
    }

    /// Item 9: unsaved text of a file deleted between two runs is offered again and can be saved under its old name.
    #[test]
    fn unsaved_text_of_a_file_deleted_between_runs_is_offered_and_can_be_saved_under_its_old_name() {
        let data = Arc::new(Folder::new("unsaved-gone-data", &[]));
        let folder = Folder::new("unsaved-gone", &[("a.txt", "one\ntwo\n"), ("sub/c.txt", "c\n")]);
        let start = || {
            let host = host_over(&data, Some(&folder), |environment| environment.start = StartOrder::AfterFirstFrame);
            Editing::in_a_window(3200.0, &folder, host)
        };
        let mut page = start();
        page.edit("a.txt");
        page.press(WorkspaceTab::Files.key());
        choose(&mut page.rt, page.window, feature_workspace::FILES_KEY, 0);
        page.edit("sub/c.txt");
        page.host.shutdown(Duration::from_secs(10));
        drop(page);

        // Delete both the root file and the whole subfolder between runs.
        folder.remove("a.txt");
        run_tool("/bin/rm", &["-r", "sub"], &folder.0);

        let mut page = start();
        draw(&mut page.rt);
        let FilesState::Listed(files) = props(&page.host, page.window).files else { panic!("listed files") };
        let marked: Vec<&str> = files.iter().filter(|file| file.dirty).map(|file| file.path.as_str()).collect();
        assert!(marked.contains(&"a.txt"), "deleted unsaved root file must be offered: {files:?}");
        assert!(marked.contains(&"sub/c.txt"), "deleted unsaved subfolder file must be offered: {files:?}");

        page.open("a.txt");
        let draft = props(&page.host, page.window).draft.expect("draft of deleted file must open");
        assert_eq!(draft.lines[0].1, "one mine");
        page.press("workspace/file-save");
        assert_eq!(said(&page.host, page.window), [Message::WorkspaceFileGone.key()]);
        page.press("workspace/file-overwrite");
        page.holds("a.txt", "one mine\ntwo\n");

        page.press(WorkspaceTab::Files.key());
        page.open("sub/c.txt");
        page.press("workspace/file-save");
        assert_eq!(said(&page.host, page.window), [Message::WorkspaceFileGone.key()]);
        page.press("workspace/file-overwrite");
        page.holds("sub/c.txt", "c mine\n");
    }

    /// Item 10: AVIF pictures are shown when the platform reads them without a new dependency; otherwise the
    /// page says this kind is not shown and offers to open it outside.
    #[test]
    fn an_avif_picture_is_shown_when_the_platform_reads_it_and_offers_to_open_outside_otherwise() {
        // Real 48x32 AVIF encoded by macOS 26.3.1 `/usr/bin/sips -s format avif` from
        // `crates/codepuppy-preview/samples/pillow.png`.
        const AVIF_HEX: &str = "000000206674797061766966000000004d695072617669666d6961666d696631000001216d65746100000000\
            0000002168646c72000000000000000070696374000000000000000000000000000000002464696e660000001c6472656600000000000000\
            010000000c75726c20000000010000000e7069746d0000000000010000002369696e6600000000000100000015696e666502000000000100\
            0061763031000000008169707270000000606970636f00000013636f6c726e636c78000200020006800000000c636c6c6900cb0040000000\
            14697370650000000000000030000000200000000969726f7400000000107069786900000000030808080000000c6176314381000c000000\
            001969706d6100000000000000010001068102030586840000001e696c6f6300000000440000010001000000010000015100000029000000\
            016d646174000000000000003912000a0d00000002a5ff3ffe0408081a1032161001920008208220b28b49cf237242568990fb863d5e";
        let folder = Folder::new("avif", &[]);
        run_tool("/bin/sh", &["-c", "printf %s \"$1\" | /usr/bin/xxd -r -p > photo.avif", "sh", AVIF_HEX], &folder.0);

        struct AllViews {
            ended: Mutex<Vec<(WindowId, Sha256Digest, bool)>>,
        }

        impl PreviewViewsPort for AllViews {
            fn serve_documents(&self, _: Arc<dyn PreviewDocumentSource>) {}
            fn laid_out_formats(&self) -> Vec<codepuppy_preview::PageFormat> {
                codepuppy_preview::PageFormat::all().collect()
            }
            fn layouts_ended(&self) -> Vec<(WindowId, Sha256Digest, bool)> {
                std::mem::take(&mut *self.ended.lock().unwrap())
            }
            fn follow_panes(&self, _: &codepuppy_preview::Snapshot) -> Vec<(WindowId, WebSurfaceError)> {
                Vec::new()
            }
            fn draw_in(&self, _: WindowId, _: &dyn ViewContainer) {}
        }

        // With platform layout support, AVIF opens in the native media surface.
        let views = Arc::new(AllViews { ended: Mutex::default() });
        let views_ref = Arc::clone(&views);
        let host = real_host(Some(&folder), |environment| {
            environment.preview_views = Some(views_ref);
            environment.preview_reader = Some(Arc::new(codepuppy_platform::PlatformPreviewReader::default()));
        });
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);
        host.workspace_action(window, WorkspaceAction::OpenFile { path: String::from("photo.avif") }).unwrap();
        host.flush_background();
        assert_eq!(
            page_state(&host, window),
            PreviewPaneState::Ready {
                format: feature_workspace::PreviewFormat::Image,
                integrity: Some(feature_workspace::IntegrityBadge::Unverified),
                body: PreviewBodyView::NativeSurface,
            },
            "AVIF must be shown via the platform view when supported"
        );

        let unsupported_card = |host: &DesktopHost, window: WindowId| {
            let page = feature_workspace::view(&props(host, window));
            let card = <&codepuppy_ui::components::PreviewCard>::try_from(
                page.find("workspace/preview-unsupported").expect("unsupported card must be shown"),
            )
            .unwrap();
            assert_eq!(card.title, codepuppy_ui::ChoiceLabel::from(Message::WorkspacePreviewUnsupported));
            assert!(
                card.actions.iter().any(|button| {
                    button.key == "workspace/preview-open-with"
                        && button.press == Some(UiIntent::Command(feature_workspace::OPEN_WITH_COMMAND))
                }),
                "must offer to open AVIF outside: {:?}",
                card.actions
            );
        };

        // If the platform fails to decode AVIF, fall back to Unsupported with Open With button.
        let digest = host.preview_pane(window).unwrap().laying_out.unwrap();
        views.ended.lock().unwrap().push((window, digest, false));
        host.poll_background();
        assert_eq!(page_state(&host, window), PreviewPaneState::Unsupported);
        unsupported_card(&host, window);

        // Without platform layout support at all, AVIF immediately says Unsupported and offers Open With.
        let no_views_host = real_host(Some(&folder), |environment| {
            environment.preview_views = None;
            environment.preview_reader = Some(Arc::new(codepuppy_platform::PlatformPreviewReader::default()));
        });
        let w2 = no_views_host.open_window(Surface::Workspace).window();
        settle(&no_views_host);
        no_views_host.workspace_action(w2, WorkspaceAction::OpenFile { path: String::from("photo.avif") }).unwrap();
        no_views_host.flush_background();
        assert_eq!(page_state(&no_views_host, w2), PreviewPaneState::Unsupported);
        unsupported_card(&no_views_host, w2);
    }

    /// Repair #1: file kind is decided by the real symlink target, not the link's name, for both preview and edit.
    #[test]
    fn symlink_target_decides_preview_kind_and_edit_eligibility() {
        let folder = Folder::new("symlink-kind", &[("notes.md", "# Title\nhello\n"), ("plain_target", "opaque\n")]);
        let samples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/codepuppy-preview/samples/");
        run_tool("/bin/cp", &[&format!("{samples}reportlab.pdf"), "report.pdf"], &folder.0);
        run_tool("/bin/ln", &["-s", "report.pdf", "latest"], &folder.0);
        run_tool("/bin/ln", &["-s", "notes.md", "current"], &folder.0);
        run_tool("/bin/ln", &["-s", "plain_target", "no_ending"], &folder.0);
        run_tool("/bin/ln", &["-s", "report.pdf", "misleading.txt"], &folder.0);

        let host = real_host(Some(&folder), |_| {});
        let window = host.open_window(Surface::Workspace).window();
        settle(&host);
        let open = |path: &str| {
            host.workspace_action(window, WorkspaceAction::OpenFile { path: path.to_owned() }).unwrap();
            settle(&host);
        };

        // Extensionless link to a PDF must open as a PDF preview (not Unsupported) and must not offer Edit.
        open("latest");
        assert!(
            matches!(
                page_state(&host, window),
                PreviewPaneState::Ready {
                    format: feature_workspace::PreviewFormat::Office(feature_workspace::OfficeKindView::Pdf),
                    ..
                }
            ),
            "latest -> report.pdf must preview as PDF, got {:?}",
            page_state(&host, window)
        );
        assert_eq!(props(&host, window).edit, feature_workspace::FileEdit::No);

        // Misleading .txt link to a PDF must still classify by real target report.pdf.
        open("misleading.txt");
        assert!(
            matches!(
                page_state(&host, window),
                PreviewPaneState::Ready {
                    format: feature_workspace::PreviewFormat::Office(feature_workspace::OfficeKindView::Pdf),
                    ..
                }
            ),
            "misleading.txt -> report.pdf must preview as PDF, got {:?}",
            page_state(&host, window)
        );
        assert_eq!(props(&host, window).edit, feature_workspace::FileEdit::No);

        // Extensionless link to Markdown must preview as Markdown, parse Markdown, and allow Edit -> Save.
        open("current");
        assert!(
            matches!(
                page_state(&host, window),
                PreviewPaneState::Ready {
                    format: feature_workspace::PreviewFormat::Markdown,
                    body: PreviewBodyView::Text { laid: feature_workspace::TextLaid::Page(_), .. },
                    ..
                }
            ),
            "current -> notes.md must preview as laid-out Markdown, got {:?}",
            page_state(&host, window)
        );
        assert_eq!(shown_text(&host, window).as_deref(), Some("# Title\nhello\n"));
        assert_eq!(props(&host, window).edit, feature_workspace::FileEdit::Yes);
        host.workspace_action(window, WorkspaceAction::EditFile { path: String::from("current") }).unwrap();
        settle(&host);
        host.core.borrow_mut().own::<WorkspaceScope>().type_in_workspace(window, String::from("# Updated"));
        host.workspace_action(window, WorkspaceAction::SaveFile { path: String::from("current") }).unwrap();
        settle(&host);
        assert_eq!(folder.read("notes.md"), "# Updated\nhello\n");

        // Extensionless link pointing to an extensionless file stays Unsupported and uneditable.
        open("no_ending");
        assert_eq!(page_state(&host, window), PreviewPaneState::Unsupported);
        assert_eq!(props(&host, window).edit, feature_workspace::FileEdit::No);
    }

    #[test]
    fn refusing_viewed_folder_reports_never_makes_a_clean_window_stale() {
        use std::sync::atomic::AtomicU64;

        use codepuppy_automation::{EngineRefusal, StageRequest, StagedProbe};
        use codepuppy_contracts::entities::{
            AccountEpoch, ApprovalRequestId, EngineGeneration, MessageId, SessionId, StagedPromptRef,
        };
        use codepuppy_contracts::primitives::{AmbiguousCause, EpochFence, MutationFailure, UtcTimestamp};
        use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot};
        use codepuppy_engine::{EngineApproval, EngineLiveNotification, EngineReadError};
        use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
        use codepuppy_session::{ControlFailure, EngineControl, HistorySnapshot, ReconcileOutcome};

        use crate::composition::engine::{
            Aspect, EngineActivatorPort, EngineDemand, EngineInstanceId, EngineLivePort, EngineRuntimePorts,
            EngineSite, EngineStart,
        };
        use crate::runtime::resource_registry::DataRootKey;
        use crate::runtime::{StartFailure, StopReport};

        struct StepClock(AtomicU64);

        impl StepClock {
            fn new(millis: u64) -> Self {
                Self(AtomicU64::new(millis))
            }

            fn advance_ms(&self, delta: u64) {
                self.0.fetch_add(delta, Ordering::SeqCst);
            }
        }

        impl ClockPort for StepClock {
            fn now_utc(&self) -> UtcTimestamp {
                UtcTimestamp::from_epoch_millis(self.0.load(Ordering::SeqCst) as i64)
            }

            fn monotonic(&self) -> MonotonicInstant {
                MonotonicInstant::from_nanos(self.0.load(Ordering::SeqCst).saturating_mul(1_000_000))
            }
        }

        #[derive(Clone, Default)]
        struct RefusingEngine {
            viewed_calls: Arc<Mutex<Vec<CanonicalDirectory>>>,
        }

        impl codepuppy_session::PromptTransportPort for RefusingEngine {
            fn submit(&self, _: &PromptSubmissionSnapshot) -> PromptAdmission {
                PromptAdmission::Admitted
            }
        }

        impl codepuppy_session::PromptReconcilePort for RefusingEngine {
            fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
                ReconcileOutcome::StillUnknown
            }
        }

        impl EngineControlPort for RefusingEngine {
            fn control(&self, _: &EngineControl) -> Result<(), ControlFailure> {
                Ok(())
            }
        }

        impl ApprovalReplyPort for RefusingEngine {
            fn reply_once(
                &self,
                _: &ApprovalRequestId,
                _: &EpochFence,
            ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
                Ok(())
            }

            fn reply_reject(
                &self,
                _: &ApprovalRequestId,
                _: &EpochFence,
            ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
                Ok(())
            }
        }

        impl RegistrationSource for RefusingEngine {
            fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
                Err(CatalogError::Unavailable)
            }
        }

        impl codepuppy_automation::AutomationEnginePort for RefusingEngine {
            fn stage(&self, _: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
                Ok(())
            }

            fn steer(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
                Ok(())
            }

            fn cancel(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
                Ok(())
            }

            fn probe(&self, _: &StagedPromptRef) -> StagedProbe {
                StagedProbe::Unreachable { cause: AmbiguousCause::Transport }
            }
        }

        impl EngineLivePort for RefusingEngine {
            fn next_notification(&self) -> Option<EngineLiveNotification> {
                None
            }

            fn history(&self, _: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
                Err(EngineReadError::SessionNotFound)
            }

            fn pending_approvals(&self, _: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
                Ok(Vec::new())
            }

            fn folder_viewed(&self, directory: &CanonicalDirectory) -> bool {
                self.viewed_calls.lock().unwrap().push(directory.clone());
                false
            }
        }

        impl EngineActivatorPort for RefusingEngine {
            fn engine_owner(&self) -> ServerOwner {
                ServerOwner::Managed
            }

            fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
                let port = Arc::new(self.clone());
                Ok(EngineRuntimePorts {
                    instance: EngineInstanceId(1),
                    generation: start.generation,
                    prompts: port.clone(),
                    control: port.clone(),
                    approvals: port.clone(),
                    registration: port.clone(),
                    automation: port.clone(),
                    live: port,
                })
            }

            fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
                StopReport::Released
            }

            fn disconnect_engine(&self, _: EngineInstanceId) {}

            fn is_behind(&self, _: EngineInstanceId, _: Aspect) -> bool {
                false
            }
        }

        let data = Arc::new(Folder::new("viewed-retry-data", &[]));
        let folder = Folder::new("viewed-retry", &[("a.txt", "a\n")]);
        let clock = Arc::new(StepClock::new(1_020_000));
        let engine = RefusingEngine::default();
        let mut lazy_out = None;
        let host = host_over(&data, Some(&folder), |environment| {
            environment.clock = clock.clone();
            let site = EngineSite {
                channel: BuildChannel::Dev,
                data_root: DataRootKey::of_path(&data.0.join("root")),
                account_epoch: AccountEpoch::new(1),
                generation: EngineGeneration::new(1),
            };
            let lazy = Arc::new(LazyEngine::new(
                Arc::new(engine.clone()),
                site,
                clock.clone(),
                Arc::clone(&environment.ids),
                Arc::clone(&environment.diagnostics),
            ));
            environment.engine_generation = EngineGeneration::new(1);
            environment.engine = Some(lazy.clone());
            lazy_out = Some(lazy);
        });
        let lazy = lazy_out.expect("engine wired");
        let window = host.open_window(Surface::Workspace).window();
        let clean = host.open_window(Surface::Settings).window();
        let _held = lazy.request_blocking(LeaseOwner::Window { id: window }, EngineDemand::user("test")).unwrap();
        settle(&host);
        let draw_both = |host: &DesktopHost| {
            host.present(window, Env::new(false, 2.0), 1280.0);
            host.present(clean, Env::new(false, 2.0), 1280.0);
        };
        draw_both(&host);
        settle(&host);
        draw_both(&host);
        let calls_before = engine.viewed_calls.lock().unwrap().len();
        assert!(calls_before >= 1, "initial folder_viewed report must have reached the refusing engine");
        assert!(!host.is_stale(window) && !host.is_stale(clean), "both windows start clean");

        clock.advance_ms(codepuppy_workspace::VIEW_RETRY_MS);
        host.poll_background();
        host.flush_background();

        assert_eq!(
            engine.viewed_calls.lock().unwrap().len(),
            calls_before + 1,
            "one retry of folder_viewed must have been sent after VIEW_RETRY_MS"
        );
        assert!(!host.is_stale(clean), "refused report_viewed_folders retry must not mark a clean window stale");
        assert!(!host.is_stale(window), "refused report_viewed_folders retry must not mark the workspace window stale");
    }

    #[test]
    fn a_press_on_an_edited_file_acts_on_the_one_that_was_drawn() {
        let folder = Folder::new("pressed-file", &[("a.txt", "one\n"), ("b.txt", "two\n")]);
        let mut page = Editing::new(&folder, None);
        let press_after_moving_to_b = |page: &mut Editing, button: &str| {
            let (x, y) = page.rt.find(button).unwrap_or_else(|| panic!("{button} not drawn"));
            page.host.workspace_action(page.window, WorkspaceAction::OpenFile { path: String::from("b.txt") }).unwrap();
            settle(&page.host);
            page.rt.pointer_down(x, y);
            page.rt.pointer_up(x, y);
            page.rt.frame(1.0 / 60.0);
            draw(&mut page.rt);
        };
        let dirty = |page: &Editing| -> Vec<String> {
            listed(&page.host, page.window).into_iter().filter(|file| file.dirty).map(|file| file.path).collect()
        };

        // Discard drawn on a.txt after preview moved to b.txt discards a.txt and keeps b.txt's draft.
        page.edit("b.txt");
        page.edit("a.txt");
        press_after_moving_to_b(&mut page, "workspace/file-discard");
        let b_draft = props(&page.host, page.window).draft.map(|draft| (draft.path, draft.lines));
        assert_eq!(
            (dirty(&page), b_draft),
            (vec![String::from("b.txt")], Some((String::from("b.txt"), vec![(0, String::from("two mine"))]))),
        );

        // Save drawn on a.txt after preview moved to b.txt writes a.txt and leaves b.txt unsaved.
        page.edit("a.txt");
        press_after_moving_to_b(&mut page, "workspace/file-save");
        assert_eq!(
            (folder.read("a.txt").as_str(), folder.read("b.txt").as_str(), dirty(&page)),
            ("one mine\n", "two\n", vec![String::from("b.txt")]),
        );

        // Overwrite drawn on a.txt's conflict page overwrites a.txt and never overwrites b.txt.
        page.open("b.txt");
        page.outside("printf 'outside b\\n' >b.txt");
        page.press("workspace/file-save");
        page.edit("a.txt");
        page.outside("printf 'outside a\\n' >a.txt");
        page.press("workspace/file-save");
        assert_eq!(said(&page.host, page.window), [Message::WorkspaceFileChangedOutside.key()]);
        press_after_moving_to_b(&mut page, "workspace/file-overwrite");
        assert_eq!(
            (folder.read("a.txt").as_str(), folder.read("b.txt").as_str(), dirty(&page)),
            ("one mine mine\n", "outside b\n", vec![String::from("b.txt")]),
        );
    }

    /// Somebody wrote the file once more since the page said what it holds, and the first of two presses finds that
    /// out: the second one was made on the page of the version before.
    #[test]
    fn a_press_writes_over_the_version_of_the_file_that_was_drawn_and_over_no_later_one() {
        let folder = Folder::new("pressed-version", &[("a.txt", "one\n")]);
        let mut page = Editing::new(&folder, None);
        page.edit("a.txt");
        page.outside("printf 'first\\n' >a.txt");
        page.press("workspace/file-save");
        assert_eq!(said(&page.host, page.window), [Message::WorkspaceFileChangedOutside.key()]);
        page.outside("printf 'second\\n' >a.txt");
        let (x, y) = page.rt.find("workspace/file-overwrite").unwrap();
        page.host
            .workspace_action(page.window, WorkspaceAction::OverwriteFile { path: String::from("a.txt") })
            .unwrap();
        settle(&page.host);
        page.rt.pointer_down(x, y);
        page.rt.pointer_up(x, y);
        page.rt.frame(1.0 / 60.0);
        draw(&mut page.rt);
        assert_eq!(folder.read("a.txt"), "second\n", "nobody was shown that it says so by now");

        page.press("workspace/file-overwrite");
        assert_eq!(folder.read("a.txt"), "one mine\n");
    }
}
