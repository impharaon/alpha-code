//! Workspace domain: project identity, memory projection, files, diffs and terminal leases
//! (writers `memory-projection`, `terminal-lease`). Design §4.2.
//!
//! Also the pure models the application shell drives: `codepuppy://` deep links and their
//! cold-start queue, first-run app state, and the data-clear quiescence state machine.
#![forbid(unsafe_code)]

mod app_state;
mod chat_reads;
pub mod commit;
mod deeplink;
mod files;
mod identity;
mod layout;
mod line_diff;
mod links;
mod memory;
mod produced;
mod project_output;
mod projects;
mod registry;
mod review;
mod review_lines;
mod sha256;
mod terminal;
mod terminal_input;
mod terminal_links;
mod terminal_rows;
mod turn_files;
mod unsaved;
mod welcome;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub use work::{
    ChangedPart, DRAFT_ROWS, DraftKey, FileDraft, LineChange, ParkedPage, SaveRecord, SaveState, TypedLine, WindowWork,
    missing_unsaved_entries,
};

pub use app_state::{
    AppStateCommand, AppStateDocument, AppStateV1, AppStateVersion, ClearAbortReason, ClearError, ClearGeneration,
    ClearLevel, ClearPhase, ClearSubsystem, DataClearCoordinator, InterfaceLanguage, UnsupportedAppStateVersion,
    WipeAuthorization, decode_app_state, encode_app_state,
};
pub use chat_reads::{ChatEngine, ChatFound, ChatMark, ChatReads, ReadStep};
pub use commit::{
    COMMIT_ASIDE_PREFIX, COMMIT_PART_PREFIX, COMMIT_STAGE_PREFIX, COMMIT_TEMP_PREFIX, COMMIT_WINBAK_PREFIX,
    CommitJournal, CommitKind, CommitOps, CommitOutcome, CommitRecord, CommitSlot, ExchangeResult, ExpectedTarget,
    FileVersion, HardLinkResult, KeptAs, MAX_ROLLBACK_SWAPS, MoveAsideResult, ObjectFacts, ObjectIdentity, ObjectKind,
    PlaceholderResult, RecoveryVerdict, TargetMatch, TargetState, UnknownCommit, UnprovenWindow, commit_target,
    compare_target, is_own_aside_name, is_own_stage_name, recover_commit, remove_target,
};
pub use deeplink::{
    DEEP_LINK_QUEUE_CAPACITY, DeepLinkError, DeepLinkQueue, DeepLinkRoute, ExtensionDeepLinkTab, Ingested,
    MAX_DEEP_LINK_BYTES, SettingsSectionId, link_to_chat, link_to_run, parse_deep_link,
};
pub use files::{
    ChangesFound, Closes, CommitSource, FOLDER_ENTRIES, FileCommitRequest, FileError, FileFailure, FileRecoveryAction,
    FileReplacePort, FileSave, FolderDisk, FolderFilesPort, FolderGitPort, GitChange, GitChangeKind, GitError, GitHunk,
    GitLineKind, KeptBeside, KeptVersion, SaveOutcome, TREE_ROWS, TreeFound, TreeLimits, TreeRow, TreeRowKind,
    git_submodule_revision, is_protected_path, uncomparable_git_revision, ways_to,
};
pub use identity::{
    DirectoryKey, DirectoryRequest, IdentityError, IdentityOptions, MAX_DISTRO_BYTES, PathNamespace, ServerTarget,
    WorkspaceFsPorts, WorkspaceLocation, WslLocation, parse_wsl_unc, project_of_folder, resolve_location,
    typed_directory, wsl_unc_path,
};
pub use layout::{LayoutChange, SidebarLayoutV1, ZoomStep};
pub use links::{LinkTarget, link_target};
pub use memory::{
    MEMORY_CONTEXT_DEFAULT_ITEMS, MEMORY_CONTEXT_DIR, MEMORY_CONTEXT_LIMIT_FILE, MEMORY_INJECTION_MAX_BYTES, Memory,
    MemoryAnswer, MemoryBatchRecord, MemoryCarrier, MemoryCommitError, MemoryContextKey, MemoryContextPorts,
    MemoryDoneRecord, MemoryDraft, MemoryEnd, MemoryError, MemoryField, MemoryFile, MemoryFilter, MemoryId,
    MemoryInput, MemoryItem, MemoryJobRecord, MemoryListing, MemoryMark, MemoryPage, MemoryPorts, MemoryPress,
    MemoryRequest, MemoryScope, MemoryService, MemoryState, MemorySyncRecord, MemoryUnread, MemoryWorkerState,
    NumberedRefresh, ReadContext, SeenMemory, SettledMemoryItem, carried_into, memory_project,
};
pub use produced::{ChatOutput, ChatWrites, FinishedFile, Made, ToolWrite, WriteKind, is_work_file};
pub use project_output::{
    FileState, OwedRun, ProjectFound, ProjectOutput, ProjectReads, ProjectUsage, SavedFile, SavedRun,
};
pub use projects::{OpenedProjects, ProjectChange};
pub use registry::{Attached, FolderChange, FolderNews, Released, VIEW_RENEW_MS, VIEW_RETRY_MS, WorkspaceRegistry};
pub use review::{
    REVIEW_SPLIT_WIDTH, ReviewBody, ReviewFile, ReviewLine, ReviewRow, ReviewSegment, ReviewShown, ReviewView,
    TurnPatch, block_row,
};
pub use review_lines::{ReviewNote, TurnPatches, TurnReview, line_row};
pub use terminal::{
    DEFAULT_TERMINAL_SIZE, InputVerdict, MAX_SIZE_REFUSALS, MAX_WHEEL_LINES_TOLD, PointerOutcome, ResizeStep,
    RoundOutcome, SELECTION_LINES_BEYOND, TERMINAL_COLORS, TERMINAL_LINES, TerminalBuffer, TerminalComposition,
    TerminalImeAction, TerminalImeEvent, TerminalInstance, TerminalPhase, TerminalPointerInput, TerminalScreen,
    TerminalScreenAct, TerminalScreenAsk, TerminalSelect, TerminalShown, TerminalSize, TerminalUserInput, WheelAction,
    merge_usable_terminals, next_terminal_after_close, poll_order, usable_terminals_of,
};
pub use terminal_input::{
    FlushOutcome, MouseAct, MouseButton, MouseEncoding, MouseReports, TERMINAL_INPUT_CHUNK, TerminalInput, TerminalKey,
    TerminalKeyAction, TerminalModes, TerminalMods, WriteStep, classify_key,
};
pub use turn_files::{HowMuch, TurnFile, TurnFiles};
pub use unsaved::UnsavedFiles;
pub use welcome::Welcome;

use codepuppy_contracts::entities::{
    CanonicalDirectory, ProjectId, ServerEndpoint, ServerOwner, WindowId, WorkspaceId,
};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, ResourceLease};
use terminal::HeldTerminal;

/// One open workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenWorkspace {
    pub id: WorkspaceId,
    pub project: ProjectId,
    pub directory: CanonicalDirectory,
    /// The server the workspace is open on.
    pub owner: ServerOwner,
    /// The windows that show it, in the order they came. None while only what windows left running in
    /// it keeps it open.
    pub windows: Vec<WindowId>,
    /// Terminal and other resource leases, owned by the workspace or by a window that is attached to
    /// it, whether that shows it or parked it.
    pub terminals: Vec<ResourceLease>,
}

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub open: Vec<OpenWorkspace>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Open or focus `directory` on `owner`'s server (at `endpoint`) in `window`.
    Attach {
        owner: ServerOwner,
        endpoint: Option<ServerEndpoint>,
        directory: String,
        window: WindowId,
    },
    /// `window` shows `workspace` now, which it is attached to, and parks every other one: what it holds
    /// in those stays, for when it comes back.
    SwitchActive {
        workspace: WorkspaceId,
        window: WindowId,
    },
    /// `window` leaves `workspace` for good, and what it holds there is released.
    Detach {
        workspace: WorkspaceId,
        window: WindowId,
    },
    /// A window closed: it detaches from every workspace.
    CloseWindow {
        window: WindowId,
    },
    AcquireLease {
        workspace: WorkspaceId,
        lease: ResourceLease,
    },
    ReleaseLease {
        workspace: WorkspaceId,
        lease: LeaseId,
        generation: LeaseGeneration,
    },
    /// Releases a whole workspace whatever windows are attached.
    Release {
        workspace: WorkspaceId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the workspace is not open")]
    NotOpen,
    #[error("the window is not attached to the workspace")]
    NotAttached,
    #[error("the lease is not held by this workspace")]
    UnknownLease,
    #[error("the lease generation is stale")]
    StaleLease,
    #[error("the lease is already held")]
    DuplicateLease,
    #[error("the lease owner is neither the workspace nor an attached window")]
    ForeignLeaseOwner,
    #[error("the directory has no workspace identity: {0}")]
    Identity(IdentityError),
    #[error("the lease could not be released")]
    ReleaseFailed,
    #[error("the folder cannot be listed: {0}")]
    NotListed(FileFailure),
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    File(#[from] FileError),
    #[error("the terminal did not start")]
    TerminalNotStarted,
}

/// Workspace resources owned by adapters.
pub trait Ports: Send + Sync {
    fn release_lease(&self, lease: &ResourceLease) -> Result<(), DomainError>;
}

/// Result of one queued command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOutcome {
    pub snapshot: Snapshot,
    /// The workspace an `Attach` landed in.
    pub attached: Option<Attached>,
    /// Leases handed to [`Ports::release_lease`].
    pub released: Vec<ResourceLease>,
    /// Leases the adapter failed to release; they are no longer tracked by the registry.
    pub release_failures: Vec<LeaseId>,
    /// Workspaces that are not open any more: no window shows them and nothing runs in them.
    pub closed: Vec<WorkspaceId>,
}

/// Where windows begin: the new ones of this run, and those of the next start.
#[derive(Debug, Default)]
struct FirstFolder {
    /// The folder of new windows, and whether it was named in this run. Else it is the one of the last run.
    now: Option<(CanonicalDirectory, bool)>,
    /// What is still to be stored of the one the next start opens again: a folder, or that there is none.
    unstored: Option<Option<CanonicalDirectory>>,
    /// Nobody opens the stored one again in this run.
    settled: bool,
}

/// What is in the middle of being done on the workspace pages.
#[derive(Default)]
struct Work {
    /// Of a window that closed only what it typed in files and did not save is left, until another one shows the
    /// file.
    windows: BTreeMap<WindowId, WindowWork>,
    /// What was typed in files in earlier runs and not saved, until a window shows the file.
    earlier: Vec<(DraftKey, FileDraft)>,
}

impl Work {
    /// What was typed in files and is not in them, that of earlier runs first.
    fn unsaved(&self) -> impl Iterator<Item = (&DraftKey, &FileDraft)> {
        let earlier = self.earlier.iter().map(|(key, draft)| (key, draft));
        let now = self.windows.values().flat_map(|work| &work.drafts);
        earlier.chain(now).filter(|(_, draft)| draft.is_changed())
    }
}

/// Serial owner of the workspace registry. Identity resolution and lease release run outside
/// the registry lock, so an adapter call never blocks a reader of the registry.
pub struct WorkspaceService<P> {
    ports: P,
    options: IdentityOptions,
    registry: Mutex<WorkspaceRegistry>,
    /// The terminals of held leases; one goes with its lease.
    terminals: Mutex<BTreeMap<LeaseId, Arc<HeldTerminal>>>,
    /// Monotonic workspace-wide terminal instance counter, never reused.
    terminal_generations: AtomicU64,
    work: Mutex<Work>,
    first: Mutex<FirstFolder>,
}

impl<P> std::fmt::Debug for WorkspaceService<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceService").field("options", &self.options).finish_non_exhaustive()
    }
}

/// `window` is closed: of what it was in the middle of only text that is in no file stays, and that of a save which
/// still runs.
fn keep_unsaved(all: &mut BTreeMap<WindowId, WindowWork>, window: WindowId) {
    let Some(WindowWork { mut drafts, save, .. }) = all.remove(&window) else { return };
    if save.state != SaveState::Saving {
        drafts.retain(|_, draft| draft.is_changed());
    }
    if !drafts.is_empty() {
        all.insert(window, WindowWork { drafts, save, closed: true, ..WindowWork::default() });
    }
}

impl<P: Ports + WorkspaceFsPorts> WorkspaceService<P> {
    pub fn new(ports: P, options: IdentityOptions) -> Self {
        let (registry, terminals, work) = (Mutex::default(), Mutex::default(), Mutex::default());
        Self {
            ports,
            options,
            registry,
            terminals,
            terminal_generations: AtomicU64::new(1),
            work,
            first: Mutex::default(),
        }
    }

    /// The start named `folder`, if any: new windows begin there.
    #[must_use]
    pub fn starting_in(mut self, folder: Option<CanonicalDirectory>) -> Self {
        self.first.get_mut().unwrap_or_else(PoisonError::into_inner).now = folder.map(|folder| (folder, true));
        self
    }

    /// Mints a workspace-wide terminal instance number, never used twice.
    pub fn next_terminal_generation(&self) -> LeaseGeneration {
        LeaseGeneration::new(self.terminal_generations.fetch_add(1, Ordering::Relaxed))
    }

    /// Returns a handle to the shared terminal buffer for an active `lease`, keeping screen text readable
    /// after the program exits and releases its active lease until the user closes the tab.
    pub fn terminal_buffer(&self, lease: LeaseId) -> Option<TerminalBuffer> {
        let registry = self.registry();
        registry.holds(lease).then(|| TerminalBuffer::from_held(Arc::clone(self.terminals().entry(lease).or_default())))
    }

    fn registry(&self) -> std::sync::MutexGuard<'_, WorkspaceRegistry> {
        // Every registry transition is applied whole before the guard drops.
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn terminals(&self) -> MutexGuard<'_, BTreeMap<LeaseId, Arc<HeldTerminal>>> {
        self.terminals.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.registry().snapshot()
    }

    /// Has `act` change the terminal of `lease`, and shows what became of it. `None`, with nothing done,
    /// when no workspace holds the lease any more. It takes as long as `act` does and keeps nobody from
    /// anything else: what is shown of the terminal meanwhile is what was there before.
    pub fn with_terminal<R>(&self, lease: LeaseId, act: impl FnOnce(&mut TerminalScreen) -> R) -> Option<R> {
        let terminal = {
            // The registry stays locked, so a release cannot come between the check and the terminal.
            let registry = self.registry();
            registry.holds(lease).then(|| Arc::clone(self.terminals().entry(lease).or_default()))?
        };
        Some(terminal.change(act))
    }

    /// What is shown of the terminal of `lease`; `None` before anything was done with it and once it closed.
    pub fn terminal(&self, lease: LeaseId) -> Option<TerminalShown> {
        self.terminals().get(&lease).map(|terminal| terminal.shown())
    }

    fn first(&self) -> MutexGuard<'_, FirstFolder> {
        self.first.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where a new window begins, and whether that was named in this run.
    pub fn first_folder(&self) -> Option<(CanonicalDirectory, bool)> {
        self.first().now.clone()
    }

    /// The user chose `folder`: new windows begin there from now on.
    pub fn folder_chosen(&self, folder: CanonicalDirectory) {
        self.first().now = Some((folder, true));
    }

    /// `folder`, the one of the last run, is open again. New windows begin there as well, unless another one was
    /// named by now.
    pub fn folder_restored(&self, folder: &CanonicalDirectory) {
        self.first().now.get_or_insert_with(|| (folder.clone(), false));
    }

    /// The user closed `folder` and no window has it any more: neither a new window nor the next start begins there.
    pub fn folder_closed(&self, folder: &CanonicalDirectory) {
        let mut first = self.first();
        first.now.take_if(|(now, _)| now == folder);
        first.unstored = Some(first.now.as_ref().map(|(now, _)| now.clone()));
        first.settled = true;
    }

    /// A window went to `folder`: the next start opens it again, and this run opens no earlier one by itself any more.
    pub fn last_folder_is(&self, folder: CanonicalDirectory) {
        let mut first = self.first();
        (first.unstored, first.settled) = (Some(Some(folder)), true);
    }

    /// Whether the last folder is another one than the stored one.
    pub fn owes_folder(&self) -> bool {
        self.first().unstored.is_some()
    }

    /// What is to be stored as the last folder, once for each change.
    pub fn take_unstored_folder(&self) -> Option<Option<CanonicalDirectory>> {
        self.first().unstored.take()
    }

    /// `folder` could not be stored; a later one is not overwritten.
    pub fn keep_unstored_folder(&self, folder: Option<CanonicalDirectory>) {
        self.first().unstored.get_or_insert(folder);
    }

    /// Whether the stored folder is to be opened again now. True once, and never when the start named one or a folder
    /// was opened another way.
    pub fn start_restoring(&self) -> bool {
        let mut first = self.first();
        !std::mem::replace(&mut first.settled, true) && first.now.is_none()
    }

    fn work(&self) -> MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a window has `workspace` still, be it that it shows another one now.
    pub fn is_attached(&self, workspace: &WorkspaceId) -> bool {
        self.registry().is_attached(workspace)
    }

    /// Lets `act` read or change what `window` is in the middle of.
    pub fn with_work<R>(&self, window: WindowId, act: impl FnOnce(&mut WindowWork) -> R) -> R {
        act(self.work().windows.entry(window).or_default())
    }

    /// Gives `window` what was typed in the file `key` in a window that closed since, or in an earlier run, unless it
    /// edits that file itself. One that is still being saved waits for how that ends. `false` when there is none.
    pub fn take_up(&self, window: WindowId, key: &DraftKey) -> bool {
        let Work { windows: all, earlier } = &mut *self.work();
        if all.get(&window).is_some_and(|work| work.drafts.contains_key(key)) {
            return false;
        }
        let settled = all.values_mut().filter(|work| work.closed && !work.is_saving());
        let of_earlier = || Some(earlier.remove(earlier.iter().rposition(|(of, _)| of == key)?).1);
        let Some(draft) = settled.rev().find_map(|work| work.drafts.remove(key)).or_else(of_earlier) else {
            return false;
        };
        all.retain(|_, work| !work.closed || !work.drafts.is_empty());
        all.entry(window).or_default().drafts.insert(key.clone(), draft);
        true
    }

    /// The files of `directory` with something typed in a window that closed since, or in an earlier run.
    pub fn left_in(&self, directory: &CanonicalDirectory) -> BTreeSet<String> {
        let Work { windows, earlier } = &*self.work();
        let left = windows.values().filter(|work| work.closed).flat_map(|work| work.drafts.keys());
        let left = left.chain(earlier.iter().map(|(key, _)| key));
        left.filter(|key| key.directory == *directory).map(|key| key.path.clone()).collect()
    }

    /// `save` of `window` ended with `outcome`, and the edit with it unless more was typed meanwhile or the file does
    /// not hold it: why not, for a window that is still there. `typed` is what its line says.
    pub fn save_ended(
        &self,
        window: WindowId,
        save: FileSave,
        outcome: SaveOutcome,
        typed: &mut String,
    ) -> Option<FileError> {
        self.no_save_runs(window, |work| work.end_save(save, outcome, typed)).flatten()
    }

    /// The save of `key` that was begun in `window` never left it: everything is as before it.
    pub fn save_not_sent(&self, window: WindowId, key: &DraftKey) {
        self.no_save_runs(window, |work| work.save_not_sent(key));
    }

    /// `end` is what became of the save of `window`. Of one that closed meanwhile only text that is in no file stays,
    /// and nobody is there to be told.
    fn no_save_runs<R>(&self, window: WindowId, end: impl FnOnce(&mut WindowWork) -> R) -> Option<R> {
        let all = &mut self.work().windows;
        let work = all.get_mut(&window)?;
        let told = end(work);
        if !work.closed {
            return Some(told);
        }
        keep_unsaved(all, window);
        None
    }

    /// What was typed in files and is not in them, in whatever window, for the next run.
    pub fn unsaved(&self) -> UnsavedFiles {
        UnsavedFiles::of(self.work().unsaved())
    }

    /// Whether that is what `files` keep.
    pub fn unsaved_are(&self, files: &UnsavedFiles) -> bool {
        files.are(self.work().unsaved())
    }

    /// Earlier runs left `files` unsaved.
    pub fn unsaved_read(&self, files: UnsavedFiles) {
        self.work().earlier.splice(..0, files.into_drafts());
    }

    /// Takes what the engine that watches an open folder reported. `false` when it is no news: no
    /// window shows the folder any more, or the same report came before.
    pub fn folder_changed(&self, change: &FolderChange) -> bool {
        self.registry().changed(change)
    }

    /// What changed in `workspace` since it was last asked, for a page that now looks again. `None`
    /// while there is nothing new or an earlier look has not [ended](Self::folder_looked_at): what is
    /// reported meanwhile is one look later on.
    pub fn take_folder_news(&self, workspace: &WorkspaceId) -> Option<FolderNews> {
        self.registry().take_news(workspace)
    }

    /// The look [`Self::take_folder_news`] asked for never came: `news` waits for the next one.
    pub fn keep_folder_news(&self, workspace: &WorkspaceId, news: FolderNews) {
        self.registry().keep_news(workspace, news);
    }

    /// The look at `workspace` that [`Self::take_folder_news`] asked for ended.
    pub fn folder_looked_at(&self, workspace: &WorkspaceId) {
        self.registry().looked_at(workspace);
    }

    /// Lets `act` read or raise how much of the files of `workspace` is listed. One listing serves all its windows, so
    /// each goes on from what is there, whoever asked for it.
    pub fn with_tree_limits<R>(
        &self,
        workspace: &WorkspaceId,
        act: impl FnOnce(&mut TreeLimits) -> R,
    ) -> Result<R, DomainError> {
        self.registry().limits_mut(workspace).map(act)
    }

    /// The folders some window shows whose engine is to be told so at `now_ms`: a folder that is
    /// looked at is never idle. Each is named at once and then every [`VIEW_RENEW_MS`], until its last
    /// window leaves it.
    pub fn viewed_folders_due(&self, now_ms: u64) -> Vec<CanonicalDirectory> {
        self.registry().views_due(now_ms)
    }

    /// The engine did not take at `now_ms` that `folders` are looked at. They are named again after
    /// [`VIEW_RETRY_MS`], as long as some window shows them.
    pub fn views_not_taken(&self, folders: &[CanonicalDirectory], now_ms: u64) {
        self.registry().views_not_taken(folders, now_ms);
    }

    /// What [`Self::viewed_folders_due`] named did not get to the engine, or another engine runs now: every
    /// open folder is named again.
    pub fn views_unknown(&self) {
        self.registry().views_unknown();
    }

    /// Runs one command: resolve, transition the registry, then release what it gave up.
    pub fn handle(&self, command: Command) -> Result<CommandOutcome, DomainError> {
        let (attached, released) = match command {
            Command::Attach { owner, endpoint, directory, window } => {
                let request = DirectoryRequest { owner, endpoint, raw: directory };
                let location = resolve_location(&self.ports, &request, self.options).map_err(DomainError::Identity)?;
                let attached = self.registry().attach(location, window)?;
                // From now on the folder of the start is the one that its name led to.
                if let Some((first, _)) = self.first().now.as_mut().filter(|(first, _)| first.as_str() == request.raw) {
                    first.clone_from(&attached.directory);
                }
                (Some(attached), Released::default())
            }
            Command::SwitchActive { workspace, window } => (None, self.registry().switch_active(&workspace, window)?),
            Command::Detach { workspace, window } => {
                let released = self.registry().detach(&workspace, window)?;
                self.work().windows.get_mut(&window).and_then(|work| work.parked.remove(&workspace));
                (None, released)
            }
            Command::CloseWindow { window } => {
                keep_unsaved(&mut self.work().windows, window);
                (None, self.registry().close_window(window))
            }
            Command::AcquireLease { workspace, lease } => {
                self.registry().add_lease(&workspace, lease)?;
                (None, Released::default())
            }
            Command::ReleaseLease { workspace, lease, generation } => {
                let lease = self.registry().release_lease(&workspace, lease, generation)?;
                (None, Released { leases: vec![lease], closed: Vec::new() })
            }
            Command::Release { workspace } => {
                let released = self.registry().release(&workspace)?;
                self.work().windows.values_mut().for_each(|work| drop(work.parked.remove(&workspace)));
                (None, released)
            }
        };
        {
            let mut terminals = self.terminals();
            released.leases.iter().for_each(|lease| drop(terminals.remove(&lease.lease_id)));
        }
        let release_failures = released
            .leases
            .iter()
            .filter(|lease| self.ports.release_lease(lease).is_err())
            .map(|lease| lease.lease_id)
            .collect();
        Ok(CommandOutcome {
            snapshot: self.snapshot(),
            attached,
            released: released.leases,
            release_failures,
            closed: released.closed,
        })
    }
}

/// What a window is in the middle of on its workspace page: what its one typed line is for, the files
/// it changed and has not saved, and the pages of the workspaces it left and may come back to.
mod work {
    use std::collections::{BTreeMap, BTreeSet};

    use codepuppy_contracts::entities::{CanonicalDirectory, WorkspaceId};
    use codepuppy_contracts::primitives::{LeaseId, RevisionToken};

    use crate::commit::{ExpectedTarget, FileVersion, ObjectIdentity, TargetState, compare_target};
    use crate::files::{FileError, FileRecoveryAction, FileSave, SaveOutcome};
    use crate::line_diff::changed;

    /// Lines of a draft a page lists at a time.
    pub const DRAFT_ROWS: usize = 400;

    /// A file by the folder it was opened in: a workspace gets a new identity each time it is opened,
    /// and an unsaved draft is still that of the same file.
    #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub struct DraftKey {
        pub directory: CanonicalDirectory,
        /// Workspace-relative.
        pub path: String,
    }

    /// What the one line a window types on its page goes to.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub enum TypedLine {
        /// The selected terminal, or the path of a folder in a window that has none.
        #[default]
        Page,
        /// The path of the folder the window goes to next.
        Folder,
        /// The selected line of a draft.
        File(DraftKey),
    }

    /// How the last save of a window went.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub enum SaveState {
        #[default]
        None,
        Saving,
        Saved,
        Failed,
        /// It may have reached the file or not.
        Unconfirmed,
    }

    /// What the last save of a window belongs to: one file, its state, and (when saved) what the file held then.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct SaveRecord {
        pub file: Option<DraftKey>,
        pub state: SaveState,
        /// What was saved, with the stamp the file had while it held that.
        pub held: Option<TargetState>,
    }

    impl SaveRecord {
        /// Whether `version` of the file is the one that was saved.
        fn holds(&self, version: FileVersion) -> bool {
            let version = ExpectedTarget::Present { version, identity: None };
            self.held.as_ref().is_some_and(|held| compare_target(&version, held).is_match())
        }
    }

    /// Unsaved file paths under `folder` that are absent from the listed filesystem entries, together with
    /// existing child folders in `folder` that contain an unsaved descendant.
    ///
    /// Each returned missing entry is `(workspace_relative_path, display_name_relative_to_folder)`.
    pub fn missing_unsaved_entries(
        folder: &str,
        listed_files: &BTreeSet<&str>,
        listed_folders: &BTreeSet<&str>,
        changed: &BTreeSet<String>,
    ) -> (BTreeSet<String>, Vec<(String, String)>) {
        let prefix = if folder.is_empty() { String::new() } else { format!("{folder}/") };
        let mut dirty_folders = BTreeSet::new();
        let mut missing = Vec::new();
        for path in changed {
            let Some(relative) = path.strip_prefix(&prefix) else { continue };
            if relative.is_empty() {
                continue;
            }
            if let Some((child_dir, _)) = relative.split_once('/') {
                let child_folder = format!("{prefix}{child_dir}");
                if listed_folders.contains(child_folder.as_str()) {
                    dirty_folders.insert(child_folder);
                    continue;
                }
            }
            if !listed_files.contains(path.as_str()) {
                missing.push((path.clone(), relative.to_owned()));
            }
        }
        (dirty_folders, missing)
    }

    /// The page of a workspace as the window left it for another one.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct ParkedPage {
        /// The folder whose files it listed, by its path; empty for the open one.
        pub folder: String,
        pub selected_change: Option<String>,
        pub selected_terminal: Option<LeaseId>,
        /// The file its preview was on.
        pub previewed: Option<String>,
        /// What was typed for the page and not sent.
        pub typed: String,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct WindowWork {
        pub line: TypedLine,
        /// What was typed for the page before the line went elsewhere; it is there again afterwards.
        pub left: String,
        pub drafts: BTreeMap<DraftKey, FileDraft>,
        pub save: SaveRecord,
        /// It goes with the window's attachment to the workspace.
        pub parked: BTreeMap<WorkspaceId, ParkedPage>,
        /// The window is gone.
        pub closed: bool,
    }

    impl WindowWork {
        /// The window typed `text` in its line. In a file that is in its draft at once: whoever asks for what is not
        /// saved never has to know what the line says.
        pub fn type_line(&mut self, text: &str) {
            if let TypedLine::File(key) = &self.line
                && let Some(draft) = self.drafts.get_mut(key)
            {
                draft.type_line(text);
            }
        }

        /// Gives the line, which says `typed`, back to the page.
        pub fn type_for_page(&mut self, typed: &mut String) {
            self.type_for(TypedLine::Page, typed);
        }

        /// Gives the line, which says `typed`, to `line` and has it say what stands there. What was typed for the page
        /// waits until it has the line back; the path of a folder nobody went to is gone.
        fn type_for(&mut self, line: TypedLine, typed: &mut String) {
            if self.line == TypedLine::Page {
                self.left = std::mem::take(typed);
            }
            *typed = match &line {
                TypedLine::Page => std::mem::take(&mut self.left),
                TypedLine::Folder => String::new(),
                TypedLine::File(key) => self.drafts.get(key).map_or("", FileDraft::line).to_owned(),
            };
            self.line = line;
        }

        /// The user asks for another folder: its path is typed next, which goes on if it was asked for before.
        pub fn ask_for_folder(&mut self, typed: &mut String) {
            if self.line != TypedLine::Folder {
                self.type_for(TypedLine::Folder, typed);
            }
        }

        /// Lets `change` have the draft of `key`, then types in the line that is selected in it while `key` is
        /// `shown`. `false` when the window has no such draft; the page has the line back then if `key` is `shown`.
        pub fn edit(
            &mut self,
            key: &DraftKey,
            shown: Option<&DraftKey>,
            typed: &mut String,
            change: impl FnOnce(&mut FileDraft),
        ) -> bool {
            let is_edited = self.drafts.get_mut(key).map(change).is_some();
            if shown == Some(key) {
                self.type_for(if is_edited { TypedLine::File(key.clone()) } else { TypedLine::Page }, typed);
            } else if !is_edited && self.line == TypedLine::File(key.clone()) {
                self.type_for_page(typed);
            }
            is_edited
        }

        /// `draft` of `key` was opened for the window, which goes on with its own if it has one by now.
        pub fn begin_edit(&mut self, key: &DraftKey, draft: FileDraft, typed: &mut String) {
            // The save of another file may still be on its way.
            self.clear_save_of(key);
            self.drafts.entry(key.clone()).or_insert(draft);
            self.edit(key, Some(key), typed, |_| ());
        }

        /// Takes the draft of `key` away; its file stays as it is.
        pub fn end_edit(&mut self, key: &DraftKey, typed: &mut String) {
            if self.line == TypedLine::File(key.clone()) {
                self.type_for_page(typed);
            }
            self.drafts.remove(key);
        }

        /// Gives the edit of `key` up while no save of it is on its way, and returns the reason it held.
        pub fn discard(&mut self, key: &DraftKey, typed: &mut String) -> Option<Option<FileError>> {
            (!self.is_saving_file(key)).then(|| {
                let error = self.drafts.get(key).and_then(FileDraft::error);
                self.end_edit(key, typed);
                self.clear_save_of(key);
                error
            })
        }

        /// The window shows the file `shown`, or none. The page has the line back once the file it is typed in is not
        /// shown any more, whatever took it away.
        pub fn shows(&mut self, shown: Option<&DraftKey>, typed: &mut String) {
            if matches!(&self.line, TypedLine::File(key) if shown != Some(key)) {
                self.type_for_page(typed);
            }
        }

        /// Whether any save is currently in flight in this window.
        pub fn is_saving(&self) -> bool {
            self.save.state == SaveState::Saving
        }

        /// Whether a save of `key` is currently in flight.
        pub fn is_saving_file(&self, key: &DraftKey) -> bool {
            self.save.state == SaveState::Saving && self.save.file.as_ref() == Some(key)
        }

        /// Clears a finished save record belonging to `key`; leaves an in-flight save or another file's
        /// record untouched.
        pub fn clear_save_of(&mut self, key: &DraftKey) {
            if !self.is_saving() && self.save.file.as_ref() == Some(key) {
                self.save = SaveRecord::default();
            }
        }

        /// How the last save of `shown` went, for a page that has `read` this version of it. It is saved only while
        /// that is what was saved: the draft may say the same and the file something else by now.
        pub fn save_for(&self, shown: Option<&DraftKey>, read: Option<FileVersion>) -> SaveState {
            let Some(key) = shown else { return SaveState::None };
            let (draft, is_own) = (self.drafts.get(key), self.save.file.as_ref() == Some(key));
            let is_as_saved = |draft: &FileDraft| {
                !draft.is_changed() && self.save.holds(FileVersion::Digest(RevisionToken::of_bytes(&draft.bytes())))
            };
            match (self.save.state, draft.and_then(FileDraft::error)) {
                (SaveState::Saving, _) if is_own => SaveState::Saving,
                (_, Some(FileError::Unconfirmed)) => SaveState::Unconfirmed,
                (_, Some(_)) => SaveState::Failed,
                (SaveState::Saved, None) if is_own => {
                    let is_there = read.is_some_and(|read| self.save.holds(read)) && draft.is_none_or(is_as_saved);
                    if is_there { SaveState::Saved } else { SaveState::None }
                }
                (SaveState::Failed, None) if is_own && draft.is_some() => SaveState::Failed,
                (SaveState::Unconfirmed, None) if is_own && draft.is_some_and(|draft| !draft.is_changed()) => {
                    SaveState::Unconfirmed
                }
                _ => SaveState::None,
            }
        }

        /// Whether the window still holds something of `key` that is not in the file.
        pub fn is_changed(&self, key: &DraftKey) -> bool {
            self.drafts.get(key).is_some_and(FileDraft::is_changed)
        }

        /// The text of `key` as the window shows it, when that is not in the file.
        pub fn unsaved(&self, key: &DraftKey) -> Option<Vec<u8>> {
            self.drafts.get(key).filter(|draft| draft.is_changed()).map(FileDraft::bytes)
        }

        /// Begins to save the draft of `key`; `None` while the window saves already, or has no such draft.
        /// `knowingly` writes over the version the draft was shown to conflict with, and over no later one.
        /// A save whose outcome is not known is looked up, whatever was typed or asked for since.
        pub fn start_save(&mut self, key: &DraftKey, knowingly: bool) -> Option<FileSave> {
            let saving = self.is_saving();
            let draft = self.drafts.get_mut(key).filter(|_| !saving)?;
            let save = match &draft.problem {
                Some(SaveProblem::Unconfirmed(save)) => FileSave { sent: true, ..save.clone() },
                problem => {
                    if let Some(SaveProblem::Conflict { now, identity }) = problem.clone().filter(|_| knowingly) {
                        draft.base = now;
                        draft.base_identity = identity;
                        draft.problem = None;
                    }
                    FileSave {
                        file: key.clone(),
                        expected: draft.base.clone(),
                        expected_identity: draft.base_identity,
                        bytes: draft.bytes(),
                        sent: false,
                    }
                }
            };
            draft.in_flight = Some(save.clone());
            self.save = SaveRecord { file: Some(key.clone()), state: SaveState::Saving, ..SaveRecord::default() };
            Some(save)
        }

        /// The save that was begun never left the window: everything is as before it.
        pub fn save_not_sent(&mut self, key: &DraftKey) {
            if let Some(draft) = self.drafts.get_mut(key) {
                draft.in_flight = None;
            }
            let unknown = self.drafts.get(key).is_some_and(|draft| draft.error() == Some(FileError::Unconfirmed));
            let state = if unknown { SaveState::Unconfirmed } else { SaveState::Failed };
            self.save = SaveRecord { file: Some(key.clone()), state, ..SaveRecord::default() };
        }

        /// [`Self::settle_save`], and the edit ends with it unless more was typed meanwhile. The line says `typed`.
        pub(crate) fn end_save(
            &mut self,
            save: FileSave,
            outcome: SaveOutcome,
            typed: &mut String,
        ) -> Option<FileError> {
            let key = save.file.clone();
            let error = self.settle_save(save, outcome);
            if error.is_none() && !self.is_changed(&key) {
                self.end_edit(&key, typed);
            }
            error
        }

        /// Keeps how `save` ended. Whatever was typed stays, and so does why it is not in the file.
        pub fn settle_save(&mut self, save: FileSave, outcome: SaveOutcome) -> Option<FileError> {
            let not_saved = |problem| (None, None, Some(problem));
            let (saved_identity, held, problem) = match outcome {
                SaveOutcome::Saved { identity, stamp, .. } => {
                    let digest = Some(RevisionToken::of_bytes(&save.bytes));
                    let held = TargetState::RegularFile { identity, bytes: save.bytes.len() as u64, digest, stamp };
                    (identity, Some(held), None)
                }
                SaveOutcome::Conflict { now, identity, .. } => not_saved(SaveProblem::Conflict { now, identity }),
                SaveOutcome::Refused(error) => not_saved(SaveProblem::Refused(error)),
                SaveOutcome::Unconfirmed => {
                    not_saved(SaveProblem::Unconfirmed(FileSave { sent: true, ..save.clone() }))
                }
            };
            let error = problem.as_ref().map(SaveProblem::error);
            let state = match error {
                None => SaveState::Saved,
                Some(FileError::Unconfirmed) => SaveState::Unconfirmed,
                Some(_) => SaveState::Failed,
            };
            self.save = SaveRecord { file: Some(save.file.clone()), state, held };
            if let Some(draft) = self.drafts.get_mut(&save.file) {
                draft.in_flight = None;
                draft.problem = problem;
                if error.is_none() {
                    draft.base = Some(save.bytes);
                    draft.base_identity = saved_identity;
                }
            }
            error
        }
    }

    /// Why what was typed is not in the file, with what the way out needs.
    #[derive(Clone, PartialEq, Eq)]
    enum SaveProblem {
        /// The file holds this instead of what the draft was made of; `None` when it is gone.
        Conflict {
            now: Option<Vec<u8>>,
            identity: Option<ObjectIdentity>,
        },
        Refused(FileError),
        Unconfirmed(FileSave),
    }

    impl SaveProblem {
        const fn error(&self) -> FileError {
            match self {
                Self::Conflict { now: Some(_), .. } => FileError::ChangedOutside,
                Self::Conflict { now: None, .. } => FileError::Gone,
                Self::Refused(error) => *error,
                Self::Unconfirmed(_) => FileError::Unconfirmed,
            }
        }
    }

    /// One line, and the characters that end it in its file: none for a last line that is not ended.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    struct Line {
        text: String,
        end: &'static str,
    }

    /// The text of a file while a window edits it line by line. Bytes the user did not touch are the
    /// file's own, line ends included.
    #[derive(Clone, PartialEq, Eq)]
    pub struct FileDraft {
        /// What the file held when the draft was made of it, last saved or knowingly written over; `None`
        /// for one that was gone by then.
        base: Option<Vec<u8>>,
        /// Platform object identity bound to `base`.
        base_identity: Option<ObjectIdentity>,
        /// Save currently in flight on the folder lane (persisted as unconfirmed if the app is killed mid-save).
        in_flight: Option<FileSave>,
        problem: Option<SaveProblem>,
        /// Never empty.
        lines: Vec<Line>,
        selected: usize,
        /// The first line the page lists.
        first: usize,
    }

    impl std::fmt::Debug for FileDraft {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            // A file may hold secrets; only its shape is shown.
            f.debug_struct("FileDraft").field("lines", &self.lines.len()).field("selected", &self.selected).finish()
        }
    }

    impl FileDraft {
        /// A draft of a file that holds `base` now; `None` when that is no text.
        pub fn open(base: Vec<u8>) -> Option<Self> {
            Self::open_with_identity(base, None)
        }

        /// [`Self::open`] bound to the file's platform object identity.
        pub fn open_with_identity(base: Vec<u8>, base_identity: Option<ObjectIdentity>) -> Option<Self> {
            let lines = lines_of(text_in(&base)?);
            Some(Self { base: Some(base), base_identity, in_flight: None, problem: None, lines, selected: 0, first: 0 })
        }

        /// What was typed in an earlier run in a file that held `base` then: `text`, last in its line `selected`.
        pub(crate) fn of_an_earlier_run(base: Option<Vec<u8>>, text: &str, selected: usize) -> Self {
            let mut lines = lines_of(text);
            if selected == lines.len() && text.ends_with('\n') {
                // The empty line below the last one was typed in.
                lines.push(Line::default());
            }
            let selected = selected.min(lines.len() - 1);
            Self {
                base,
                base_identity: None,
                in_flight: None,
                problem: None,
                first: selected.saturating_sub(DRAFT_ROWS / 2),
                lines,
                selected,
            }
        }

        pub(crate) fn mark_unconfirmed_from_earlier_run(
            &mut self,
            file: DraftKey,
            expected: Option<Vec<u8>>,
            bytes: Vec<u8>,
        ) {
            self.problem =
                Some(SaveProblem::Unconfirmed(FileSave { file, expected, expected_identity: None, bytes, sent: true }));
        }

        /// What the file held as the draft was made of it, as far as that is text.
        pub(crate) fn base_text(&self) -> Option<&str> {
            std::str::from_utf8(self.base.as_deref()?).ok()
        }

        /// Unconfirmed or in-flight save as text for persistence across restarts.
        pub(crate) fn pending_save_text(&self) -> Option<(Option<&str>, &str)> {
            let save = match (&self.problem, &self.in_flight) {
                (Some(SaveProblem::Unconfirmed(save)), _) => save,
                (_, Some(save)) => save,
                _ => return None,
            };
            let text = std::str::from_utf8(&save.bytes).ok()?;
            let expected = match save.expected.as_deref() {
                Some(bytes) => Some(std::str::from_utf8(bytes).ok()?),
                None => None,
            };
            Some((expected, text))
        }

        /// Why the last save of it did not work; `None` when it did or there was none.
        pub fn error(&self) -> Option<FileError> {
            self.problem.as_ref().map(SaveProblem::error)
        }

        /// What somebody else made of the file, where a save has to write over it: two are equal when the same file
        /// holds the same. `None` while nothing is in the way.
        pub fn outside(&self) -> Option<RevisionToken> {
            let Some(SaveProblem::Conflict { now, identity }) = &self.problem else { return None };
            let mut found = format!("{:?} {identity:?} ", now.as_ref().map(Vec::len)).into_bytes();
            found.extend(now.iter().flatten());
            Some(RevisionToken::of_bytes(&found))
        }

        /// What the file holds as far as is known; nothing when it is gone.
        fn in_file(&self) -> Option<&[u8]> {
            match &self.problem {
                Some(SaveProblem::Conflict { now, .. }) => now.as_deref(),
                _ => self.base.as_deref(),
            }
        }

        /// What a save writes.
        pub fn bytes(&self) -> Vec<u8> {
            self.lines.iter().flat_map(|line| [line.text.as_bytes(), line.end.as_bytes()]).flatten().copied().collect()
        }

        /// [`Self::bytes`] as the text they are.
        pub(crate) fn text(&self) -> String {
            self.lines.iter().flat_map(|line| [&*line.text, line.end]).collect()
        }

        /// Whether it says something its file does not.
        pub fn is_changed(&self) -> bool {
            self.in_file().is_none_or(|file| !self.says(file))
        }

        /// Whether a save writes `bytes`.
        pub(crate) fn says(&self, bytes: &[u8]) -> bool {
            let mut rest = bytes;
            for part in self.lines.iter().flat_map(|line| [line.text.as_bytes(), line.end.as_bytes()]) {
                let Some(left) = rest.strip_prefix(part) else { return false };
                rest = left;
            }
            rest.is_empty()
        }

        /// How many lines it has: at least one.
        pub fn line_count(&self) -> usize {
            self.lines.len()
        }

        /// The lines a page lists now, each with its index.
        pub fn listed(&self) -> impl Iterator<Item = (usize, &str)> {
            let shown = self.lines.iter().enumerate().skip(self.first).take(DRAFT_ROWS);
            shown.map(|(index, line)| (index, line.text.as_str()))
        }

        /// Lists the lines from `first` on.
        pub fn list_from(&mut self, first: usize) {
            self.first = first.min(self.lines.len().saturating_sub(1));
        }

        /// The index of the line that is typed in.
        pub fn selected(&self) -> usize {
            self.selected
        }

        /// The text of the line that is typed in.
        pub fn line(&self) -> &str {
            self.lines.get(self.selected).map_or("", |line| &line.text)
        }

        /// Types in the line at `index`, if there is one.
        pub fn select(&mut self, index: usize) {
            if index < self.lines.len() {
                self.selected = index;
            }
        }

        /// The line that is typed in now says `text`.
        pub fn type_line(&mut self, text: &str) {
            if let Some(line) = self.lines.get_mut(self.selected).filter(|line| line.text != text) {
                text.clone_into(&mut line.text);
                self.may_try_again();
            }
        }

        /// A file nobody could write here may be one of the folder again by the time the user goes on with
        /// it: another text is let try, or the only way out would be to give it up.
        fn may_try_again(&mut self) {
            if self.error().is_some_and(|error| error.recovery() == FileRecoveryAction::ChooseAnotherFile) {
                self.problem = None;
            }
        }

        /// Adds an empty line below the one that is typed in, and types there.
        pub fn insert_below(&mut self) {
            self.may_try_again();
            let ended = self.lines.iter().map(|line| line.end).find(|end| !end.is_empty()).unwrap_or("\n");
            let Some(line) = self.lines.get_mut(self.selected) else { return };
            // The new line ends as this one did; this one needs an end now that something follows it.
            let end = line.end;
            line.end = if end.is_empty() { ended } else { end };
            self.selected += 1;
            self.lines.insert(self.selected, Line { text: String::new(), end });
            if self.selected >= self.first + DRAFT_ROWS {
                self.first += 1;
            }
        }

        /// Takes the line that is typed in away and types in the one that takes its place.
        pub fn remove_line(&mut self) {
            self.may_try_again();
            if self.selected < self.lines.len() {
                self.lines.remove(self.selected);
            }
            if self.lines.is_empty() {
                self.lines.push(Line::default());
            }
            self.selected = self.selected.min(self.lines.len() - 1);
            self.first = self.first.min(self.selected);
        }

        /// Everything a save would change in the file as it is known now, from the top. `None` when the file holds no
        /// text any more: nobody can say what of it changes.
        pub fn changed_parts(&self) -> Option<Vec<ChangedPart>> {
            let before: Vec<(&str, &str)> = lines_in(text_in(self.in_file().unwrap_or_default())?).collect();
            let mut after: Vec<(&str, &str)> = self.lines.iter().map(|line| (&*line.text, line.end)).collect();
            // An empty last line that is not ended is nothing in the file.
            after.pop_if(|line| *line == ("", ""));
            let mut parts: Vec<ChangedPart> = Vec::new();
            let (mut stays, mut follows) = (0, 0);
            for place in changed(&before, &after) {
                let between = place.before.start - stays;
                let is_near = between <= follows + LINES_AROUND;
                let around = if is_near { between } else { LINES_AROUND };
                let first = place.before.start - around;
                if !is_near || parts.is_empty() {
                    if let Some(part) = parts.last_mut() {
                        part.lines.extend(staying(&before[stays..stays + follows]));
                    }
                    parts.push(ChangedPart { begins: [first + 1, place.after.start - around + 1], lines: Vec::new() });
                }
                let Some(part) = parts.last_mut() else { break };
                part.lines.extend(staying(&before[first..place.before.start]));
                let (goes, comes) = (&before[place.before.clone()], &after[place.after.clone()]);
                // Only the end of a line is another one, which its text does not show.
                let is_end = goes.len() == comes.len() && goes.iter().zip(comes).all(|(old, new)| old.0 == new.0);
                let written = |(text, end): &(&str, &str)| match *end {
                    "\r\n" if is_end => format!("{text}␍␊"),
                    "\n" if is_end => format!("{text}␊"),
                    _ => (*text).to_owned(),
                };
                part.lines.extend(goes.iter().map(|line| (LineChange::Goes, written(line))));
                part.lines.extend(comes.iter().map(|line| (LineChange::Comes, written(line))));
                (stays, follows) = (place.before.end, LINES_AROUND);
            }
            if let Some(part) = parts.last_mut() {
                part.lines.extend(staying(&before[stays..before.len().min(stays + follows)]));
            }
            Some(parts)
        }
    }

    /// Lines that stay shown above and below what changes.
    const LINES_AROUND: usize = 3;

    /// What a save makes of a line.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum LineChange {
        Stays,
        Goes,
        Comes,
    }

    /// Lines that change together, with a few around them that stay.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ChangedPart {
        /// Which line of the file it begins with and which one of the draft, counted from 1.
        pub begins: [usize; 2],
        pub lines: Vec<(LineChange, String)>,
    }

    fn staying<'a>(lines: &'a [(&str, &str)]) -> impl Iterator<Item = (LineChange, String)> + 'a {
        lines.iter().map(|(text, _)| (LineChange::Stays, (*text).to_owned()))
    }

    /// The text `bytes` are, if they are any.
    fn text_in(bytes: &[u8]) -> Option<&str> {
        std::str::from_utf8(bytes).ok().filter(|text| !text.contains('\0'))
    }

    /// The lines of `text`, each with the characters that end it.
    fn lines_in(text: &str) -> impl Iterator<Item = (&str, &'static str)> {
        text.split_inclusive('\n').map(|line| {
            let end = ["\r\n", "\n"].into_iter().find(|end| line.ends_with(end)).unwrap_or_default();
            (line.strip_suffix(end).unwrap_or(line), end)
        })
    }

    /// The lines of a draft that says `text`: at least one.
    fn lines_of(text: &str) -> Vec<Line> {
        let mut lines: Vec<Line> = lines_in(text).map(|(text, end)| Line { text: text.to_owned(), end }).collect();
        if lines.is_empty() {
            lines.push(Line::default());
        }
        lines
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    mod tests {
        use super::*;
        use crate::commit::TargetMatch;

        fn draft(text: &str) -> FileDraft {
            FileDraft::open(text.as_bytes().to_vec()).unwrap()
        }

        fn text(draft: &FileDraft) -> String {
            String::from_utf8(draft.bytes()).unwrap()
        }

        /// The lines a save takes out of the file, and those it puts there.
        fn changed_lines(draft: &FileDraft) -> (Vec<String>, Vec<String>) {
            let lines: Vec<_> = draft.changed_parts().unwrap().into_iter().flat_map(|part| part.lines).collect();
            let of = |wanted| {
                let those = lines.iter().filter(|(change, _)| *change == wanted);
                those.map(|(_, text)| text.clone()).collect()
            };
            (of(LineChange::Goes), of(LineChange::Comes))
        }

        /// The file `theirs` became another one while the draft of `file` was typed in: what `drafted` would change
        /// in it.
        fn against(theirs: &[u8], mut drafted: FileDraft) -> Option<Vec<ChangedPart>> {
            drafted.problem = Some(SaveProblem::Conflict { now: Some(theirs.to_vec()), identity: None });
            drafted.changed_parts()
        }

        /// Nothing of what a save takes back or brings is left out, wherever it is, and nothing else is said to
        /// change.
        #[test]
        fn a_draft_is_compared_in_parts_and_as_a_whole() {
            let file: String = (1..=300).map(|line| format!("line {line}\n")).collect();
            let mut mine = draft(&file);
            mine.type_line("mine");
            let theirs =
                file.replace("line 300\n", "theirs\n").replace("line 150\n", "").replace("line 154\n", "154\n");
            let parts = against(theirs.as_bytes(), mine).unwrap();
            let shown: Vec<_> = parts.iter().map(|part| (part.begins, part.lines.len())).collect();
            // One line of each kind and three below; four that stay between two places that are near; three above.
            assert_eq!(shown, [([1, 1], 5), ([147, 147], 3 + 1 + 3 + 2 + 3), ([296, 297], 5)]);
            let change = |change, text: &str| (change, text.to_owned());
            assert_eq!(parts[0].lines[..2], [change(LineChange::Goes, "line 1"), change(LineChange::Comes, "mine")]);
            assert_eq!(parts[1].lines[3], change(LineChange::Comes, "line 150"));
            assert_eq!(
                parts[2].lines[2..],
                [
                    change(LineChange::Stays, "line 299"),
                    change(LineChange::Goes, "theirs"),
                    change(LineChange::Comes, "line 300"),
                ]
            );

            // More than any page shows at once is all there.
            let other: String = (1..=5_000).map(|line| format!("other {line}\n")).collect();
            let lines: usize =
                against(other.as_bytes(), draft(&file)).unwrap().iter().map(|part| part.lines.len()).sum();
            assert_eq!(lines, 5_300);

            // Lines that only end otherwise say so.
            let ends = against(b"one\r\ntwo\r\n", draft("one\ntwo\n")).unwrap();
            let ends: Vec<&str> = ends[0].lines.iter().map(|(_, text)| text.as_str()).collect();
            assert_eq!(ends, ["one␍␊", "two␍␊", "one␊", "two␊"]);
            assert_eq!(against(b"one", draft("one\n")).unwrap()[0].lines.len(), 2);

            assert_eq!(against(b"\0\xff", draft("one\n")), None, "it is no text any more");
            assert_eq!((draft("").changed_parts(), draft("a\n").changed_parts()), (Some(Vec::new()), Some(Vec::new())));
        }

        #[test]
        fn a_draft_nobody_typed_in_is_the_file_byte_for_byte() {
            for file in ["", "\n", "a", "a\n", "a\r\nb\n\nc", "\u{feff}a\r\n", "a\rb\n"] {
                let draft = draft(file);
                assert_eq!((text(&draft).as_str(), draft.is_changed()), (file, false), "{file:?}");
            }
            assert_eq!(FileDraft::open(vec![0xff, 0xfe]), None);
            assert_eq!(FileDraft::open(b"a\0b".to_vec()), None);
        }

        #[test]
        fn lines_are_typed_added_and_removed_and_only_they_change() {
            let mut edited = draft("one\r\ntwo\r\nthree");
            edited.select(1);
            edited.type_line("2");
            assert_eq!((text(&edited).as_str(), edited.is_changed()), ("one\r\n2\r\nthree", true));
            assert_eq!(changed_lines(&edited), (vec!["two".to_owned()], vec!["2".to_owned()]));
            edited.type_line("two");
            assert!(!edited.is_changed(), "typed back is no change");

            edited.select(9);
            assert_eq!(edited.selected(), 1, "there is no such line");
            edited.insert_below();
            edited.type_line("two and a half");
            assert_eq!(text(&edited), "one\r\ntwo\r\ntwo and a half\r\nthree");
            assert_eq!(changed_lines(&edited), (Vec::new(), vec!["two and a half".to_owned()]));
            edited.remove_line();
            assert_eq!((text(&edited).as_str(), edited.line()), ("one\r\ntwo\r\nthree", "three"));

            // Below a last line that is not ended the new one is not ended either.
            edited.insert_below();
            edited.type_line("four");
            assert_eq!(text(&edited), "one\r\ntwo\r\nthree\r\nfour");
        }

        #[test]
        fn an_empty_file_has_a_line_to_type_in_and_so_has_one_whose_lines_were_all_removed() {
            let mut edited = draft("");
            edited.type_line("first");
            edited.insert_below();
            assert_eq!(text(&edited), "first\n");
            edited.remove_line();
            edited.remove_line();
            assert_eq!((edited.line_count(), edited.line(), edited.is_changed()), (1, "", false));
        }

        #[test]
        fn a_long_file_is_listed_a_part_at_a_time_and_follows_what_is_typed() {
            let mut edited = draft(&"x\n".repeat(1_000));
            let listed = |draft: &FileDraft| {
                let rows: Vec<usize> = draft.listed().map(|(index, _)| index).collect();
                (rows[0], rows.len())
            };
            assert_eq!(listed(&edited), (0, DRAFT_ROWS));
            edited.select(DRAFT_ROWS - 1);
            edited.insert_below();
            assert_eq!(listed(&edited), (1, DRAFT_ROWS), "the new line is among them");
            edited.list_from(800);
            assert_eq!(listed(&edited), (800, 201));
            edited.list_from(usize::MAX);
            assert_eq!(listed(&edited), (1_000, 1));
        }

        #[test]
        fn what_is_typed_is_at_once_where_it_was_typed_for() {
            let (mut work, key) = working("one\ntwo\n", "one");
            let other = DraftKey { path: String::from("b.txt"), ..key.clone() };
            let mut typed = String::from("/repo");
            work.type_line(&typed);
            assert!(!work.is_changed(&key), "that was for the page");
            assert!(work.edit(&key, Some(&key), &mut typed, |draft| draft.select(1)));
            assert_eq!(typed, "two", "the selected line is there to be typed on");
            work.type_line("2");
            assert_eq!((work.is_changed(&key), work.unsaved(&key).as_deref()), (true, Some(&b"one\n2\n"[..])));
            assert!(work.edit(&key, Some(&key), &mut typed, |draft| draft.select(0)));
            assert_eq!((typed.as_str(), work.unsaved(&key).as_deref()), ("one", Some(&b"one\n2\n"[..])));

            // The page has its line back once another file is shown, and none is written in after that.
            work.shows(Some(&key), &mut typed);
            assert_eq!(typed, "one");
            work.shows(Some(&other), &mut typed);
            assert_eq!(typed, "/repo");
            work.type_line("/repo/more");
            assert_eq!(work.unsaved(&key).as_deref(), Some(&b"one\n2\n"[..]));

            // The path of another folder begins empty and goes on, but not where the page goes on.
            work.ask_for_folder(&mut typed);
            assert_eq!(typed, "");
            typed.push_str("/els");
            work.ask_for_folder(&mut typed);
            assert_eq!(typed, "/els");
            assert!(!work.edit(&other, Some(&other), &mut typed, FileDraft::insert_below), "there is no such draft");
            assert_eq!((typed.as_str(), &work.line), ("/repo", &TypedLine::Page));
            assert!(work.edit(&key, Some(&other), &mut typed, FileDraft::insert_below));
            assert_eq!(
                (typed.as_str(), &work.line),
                ("/repo", &TypedLine::Page),
                "editing an unshown file leaves the line"
            );
        }

        #[test]
        fn a_file_that_was_read_late_takes_nothing_of_what_was_typed_and_its_line_goes_with_the_edit() {
            let (mut work, key) = working("one\n", "mine");
            let other = DraftKey { path: String::from("b.txt"), ..key.clone() };
            let mut typed = String::from("/repo");
            work.begin_edit(&key, draft("one\n"), &mut typed);
            assert_eq!((typed.as_str(), work.unsaved(&key).as_deref()), ("mine", Some(&b"mine\n"[..])));
            work.start_save(&key, false).unwrap();
            work.begin_edit(&other, draft("two\n"), &mut typed);
            assert_eq!((typed.as_str(), work.is_saving_file(&key)), ("two", true), "the save is on its way still");
            work.end_edit(&key, &mut typed);
            assert_eq!(typed, "two", "that is the line of the other one");
            work.end_edit(&other, &mut typed);
            assert_eq!((typed.as_str(), work.drafts.len()), ("/repo", 0));
        }

        #[test]
        fn what_was_typed_after_a_save_began_is_still_a_change() {
            let (mut work, key) = working("one\n", "two");
            let other = DraftKey { path: String::from("b.txt"), ..key.clone() };
            let save = work.start_save(&key, false).unwrap();
            assert_eq!(
                (work.save_for(Some(&key), None), work.start_save(&key, true)),
                (SaveState::Saving, None),
                "one at a time"
            );
            assert_eq!(work.save_for(Some(&other), None), SaveState::None, "saving status belongs to one file");
            work.drafts.get_mut(&key).unwrap().type_line("three");
            assert_eq!(work.settle_save(save, SaveOutcome::saved()), None);
            let edited = &work.drafts[&key];
            assert_eq!((edited.is_changed(), work.save.state), (true, SaveState::Saved));
            assert_eq!(work.save_for(Some(&key), None), SaveState::None, "newer unsaved text is not saved");
            assert_eq!(changed_lines(edited), (vec!["two".to_owned()], vec!["three".to_owned()]));

            // What was typed since is deleted again: the file may hold something else by now.
            let says = |work: &WindowWork, key, version: &FileVersion| work.save_for(Some(key), Some(version.clone()));
            let text = |text: &[u8]| FileVersion::Digest(RevisionToken::of_bytes(text));
            work.drafts.get_mut(&key).unwrap().type_line("two");
            assert_eq!(says(&work, &key, &text(b"two\n")), SaveState::Saved);
            assert_eq!(says(&work, &key, &text(b"outside\n")), SaveState::None);
            work.drafts.get_mut(&key).unwrap().type_line("three");

            let next = work.start_save(&key, false).unwrap();
            let stamps = [RevisionToken::of_bytes(b"disk-v1"), RevisionToken::of_bytes(b"disk-v2")];
            let stamp = Some(stamps[0].clone());
            let outcome = SaveOutcome::Saved { identity: None, unproven: Vec::new(), stamp };
            assert_eq!(work.settle_save(next, outcome), None);
            let [saved_part, other_part] = stamps.map(FileVersion::Stamp);
            for has_draft in [true, false] {
                if !has_draft {
                    work.drafts.remove(&key);
                }
                for (saved, outside) in [(&text(b"three\n"), &text(b"outside\n")), (&saved_part, &other_part)] {
                    assert_eq!(says(&work, &key, saved), SaveState::Saved, "{saved:?} {has_draft}");
                    assert_eq!(says(&work, &key, outside), SaveState::None, "{outside:?} {has_draft}");
                    assert_eq!(says(&work, &other, saved), SaveState::None, "{saved:?} {has_draft}");
                }
                assert_eq!(work.save_for(Some(&key), None), SaveState::None, "nobody has read what the file holds");
            }
        }

        /// A window that opened `file` and typed `typed` in its first line.
        fn working(file: &str, typed: &str) -> (WindowWork, DraftKey) {
            let key = DraftKey { directory: CanonicalDirectory::new("/repo").unwrap(), path: String::from("a.txt") };
            let mut draft = draft(file);
            draft.type_line(typed);
            (WindowWork { drafts: [(key.clone(), draft)].into(), ..WindowWork::default() }, key)
        }

        #[test]
        fn a_version_of_somebody_else_is_shown_and_only_that_one_is_written_over() {
            let (mut work, key) = working("one\n", "mine");
            let id = |n| Some(ObjectIdentity { volume: 1, object: n });
            let theirs = |text: &str, obj| SaveOutcome::Conflict {
                now: Some(text.as_bytes().to_vec()),
                identity: id(obj),
                reason: TargetMatch::OtherContent,
            };
            let save = work.start_save(&key, false).unwrap();
            assert_eq!(work.settle_save(save, theirs("theirs\n", 2)), Some(FileError::ChangedOutside));
            assert_eq!(work.save_for(Some(&key), None), SaveState::Failed);
            let shown = changed_lines(&work.drafts[&key]);
            assert_eq!(shown, (vec!["theirs".to_owned()], vec!["mine".to_owned()]), "the two versions");

            // An ordinary save does not write over what it was not asked to.
            let save = work.start_save(&key, false).unwrap();
            assert_eq!((save.expected.as_deref(), save.expected_identity), (Some(&b"one\n"[..]), None));
            work.settle_save(save, theirs("theirs\n", 2));
            let save = work.start_save(&key, true).unwrap();
            assert_eq!(
                (save.expected.as_deref(), save.expected_identity),
                (Some(&b"theirs\n"[..]), id(2)),
                "overwrite binds both the content and the identity the user saw"
            );
            // A save that met another reason keeps what the user agreed to.
            assert_eq!(work.settle_save(save, SaveOutcome::Refused(FileError::Full)), Some(FileError::Full));
            let retry = work.start_save(&key, false).unwrap();
            assert_eq!((retry.expected.as_deref(), retry.expected_identity), (Some(&b"theirs\n"[..]), id(2)));
        }

        #[test]
        fn a_file_that_is_gone_is_written_anew_only_when_asked_and_what_was_typed_counts_as_a_change() {
            let (mut work, key) = working("one\n", "one");
            let save = work.start_save(&key, false).unwrap();
            assert_eq!(
                work.settle_save(
                    save,
                    SaveOutcome::Conflict { now: None, identity: None, reason: TargetMatch::Absent }
                ),
                Some(FileError::Gone)
            );
            assert!(work.is_changed(&key), "the file does not have it any more");
            let overwrite = work.start_save(&key, true).unwrap();
            assert_eq!((overwrite.expected, overwrite.expected_identity), (None, None));
        }

        #[test]
        fn a_save_nobody_heard_of_is_looked_up_and_never_sent_again() {
            let (mut work, key) = working("one\n", "two");
            let sent = work.start_save(&key, false).unwrap();
            assert_eq!(work.settle_save(sent.clone(), SaveOutcome::Unconfirmed), Some(FileError::Unconfirmed));
            assert_eq!(work.save_for(Some(&key), None), SaveState::Unconfirmed);
            work.drafts.get_mut(&key).unwrap().type_line("three");
            for knowingly in [false, true] {
                let look = work.start_save(&key, knowingly).unwrap();
                assert_eq!((look.sent, &look.bytes, &look.expected), (true, &sent.bytes, &sent.expected));
                work.save_not_sent(&key);
                assert_eq!(work.save_for(Some(&key), None), SaveState::Unconfirmed, "it is still not known");
            }
            let look = work.start_save(&key, false).unwrap();
            assert_eq!(work.settle_save(look, SaveOutcome::saved()), None);
            assert_eq!(changed_lines(&work.drafts[&key]), (vec!["two".to_owned()], vec!["three".to_owned()]));
        }

        #[test]
        fn missing_unsaved_entries_surface_deleted_files_and_mark_existing_parent_folders() {
            let changed: BTreeSet<String> =
                ["a.txt", "kept/x.txt", "gone/y.txt", "present.txt"].into_iter().map(str::to_owned).collect();
            let listed_files = BTreeSet::from(["present.txt"]);
            let listed_folders = BTreeSet::from(["kept"]);
            let (dirty_folders, missing) = missing_unsaved_entries("", &listed_files, &listed_folders, &changed);
            assert_eq!(dirty_folders, BTreeSet::from([String::from("kept")]));
            assert_eq!(
                missing,
                vec![
                    (String::from("a.txt"), String::from("a.txt")),
                    (String::from("gone/y.txt"), String::from("gone/y.txt"))
                ]
            );
            let (sub_dirty, sub_missing) =
                missing_unsaved_entries("kept", &BTreeSet::new(), &BTreeSet::new(), &changed);
            assert!(sub_dirty.is_empty());
            assert_eq!(sub_missing, vec![(String::from("kept/x.txt"), String::from("x.txt"))]);
        }

        /// The same text would be refused again. Another one may meet a file that is one of the folder by then.
        #[test]
        fn only_another_text_forgets_that_the_file_took_none() {
            let edits: [fn(&mut FileDraft); 3] =
                [|draft| draft.type_line("three"), FileDraft::insert_below, FileDraft::remove_line];
            for refused in [FileError::Protected, FileError::NotInFolder, FileError::NoText, FileError::NoPermission] {
                for edit in edits {
                    let (mut work, key) = working("one\n", "two");
                    let save = work.start_save(&key, false).unwrap();
                    work.settle_save(save, SaveOutcome::Refused(refused));
                    let draft = work.drafts.get_mut(&key).unwrap();
                    draft.select(0);
                    draft.type_line("two");
                    assert_eq!(draft.error(), Some(refused), "nothing else was typed");
                    edit(draft);
                    let stays = Some(refused).filter(|error| *error == FileError::NoPermission);
                    assert_eq!(draft.error(), stays, "{refused:?}");
                }
            }
        }

        #[test]
        fn a_printed_draft_shows_nothing_of_its_file() {
            assert!(!format!("{:?}", draft("password=7f3a")).contains("7f3a"));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::LeaseOwner;
    use codepuppy_contracts::storage::StorageFailure;

    use super::*;

    #[test]
    fn snapshot_starts_without_workspaces() {
        assert!(Snapshot::default().open.is_empty());
    }

    #[derive(Default)]
    pub(super) struct Adapter {
        released: Mutex<Vec<LeaseId>>,
        refuse: Option<LeaseId>,
    }

    impl Ports for Adapter {
        fn release_lease(&self, lease: &ResourceLease) -> Result<(), DomainError> {
            if self.refuse == Some(lease.lease_id) {
                return Err(DomainError::ReleaseFailed);
            }
            self.released.lock().unwrap().push(lease.lease_id);
            Ok(())
        }
    }

    impl WorkspaceFsPorts for Adapter {
        fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
            let target = if raw == "/link" { "/repo" } else { raw };
            CanonicalDirectory::new(target).map_err(|_| StorageFailure::NotAFile)
        }
    }

    fn attach(service: &WorkspaceService<Adapter>, directory: &str, window: u64) -> WorkspaceId {
        let command = Command::Attach {
            owner: ServerOwner::Managed,
            endpoint: None,
            directory: directory.to_owned(),
            window: WindowId::new(window),
        };
        service.handle(command).unwrap().attached.unwrap().workspace
    }

    #[test]
    fn two_windows_share_a_workspace_and_its_terminal_outlives_the_first() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let id = attach(&service, "/repo", 1);
        assert_eq!(attach(&service, "/link", 2), id, "a symlinked spelling reuses the workspace");
        let wrote = |bytes: &[u8]| service.with_terminal(LeaseId::new(7), |screen| screen.feed(bytes)).is_some();
        let text = || service.terminal(LeaseId::new(7)).map(|shown| shown.view.text());
        assert!(!wrote(b"early"), "nothing holds the lease yet");
        let terminal = ResourceLease {
            lease_id: LeaseId::new(7),
            owner: LeaseOwner::Workspace { id: id.clone() },
            generation: LeaseGeneration::new(1),
        };
        service.handle(Command::AcquireLease { workspace: id.clone(), lease: terminal.clone() }).unwrap();
        let first = service.handle(Command::CloseWindow { window: WindowId::new(1) }).unwrap();
        assert!(first.released.is_empty());
        assert!(service.ports.released.lock().unwrap().is_empty());
        assert!(wrote(b"still here"));
        assert_eq!(text().as_deref(), Some("still here"));
        let last = service.handle(Command::CloseWindow { window: WindowId::new(2) }).unwrap();
        assert_eq!(last.released, [terminal]);
        assert_eq!(last.closed, [id]);
        assert_eq!(*service.ports.released.lock().unwrap(), [LeaseId::new(7)]);
        assert!(!wrote(b"late"));
        assert_eq!(text(), None, "the screen goes with the lease");
        assert!(last.snapshot.open.is_empty());
    }

    #[test]
    fn a_folder_is_watched_and_viewed_until_its_last_window_leaves_it() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let report = |event: &str, file: &str| {
            let directory = CanonicalDirectory::new("/repo").unwrap();
            service.folder_changed(&FolderChange { event: event.to_owned(), directory, file: file.to_owned() })
        };
        assert!(!report("evt_0", "/repo/a.txt"), "nobody has the folder open");
        let id = attach(&service, "/repo", 1);
        attach(&service, "/repo", 2);
        assert_eq!(service.viewed_folders_due(0).len(), 1, "one folder, however many windows show it");

        assert!(report("evt_1", "/repo/a.txt"));
        assert!(!report("evt_1", "/repo/a.txt"), "the same report again is no news");
        assert!(report("evt_2", "/repo/a.txt") && report("evt_3", "/repo/src/b.txt"));
        let news = service.take_folder_news(&id).unwrap();
        assert!(news.names("a.txt") && news.names("src/b.txt") && !news.names("src"));
        // One look at a time: what comes meanwhile is the next one.
        assert!(report("evt_4", "/repo/c.txt"));
        assert_eq!(service.take_folder_news(&id), None);
        service.folder_looked_at(&id);
        let later = service.take_folder_news(&id).unwrap();
        // The look could not even start: nothing of it is lost.
        assert!(report("evt_4b", "/repo/d.txt"));
        service.keep_folder_news(&id, later);
        let both = service.take_folder_news(&id).unwrap();
        assert!(both.names("c.txt") && both.names("d.txt"));
        service.folder_looked_at(&id);
        assert_eq!(service.take_folder_news(&id), None);

        let detach = |window| Command::Detach { workspace: id.clone(), window: WindowId::new(window) };
        service.handle(detach(1)).unwrap();
        assert!(report("evt_5", "/repo/d.txt"), "the other window still shows it");
        assert_eq!(service.viewed_folders_due(VIEW_RENEW_MS - 1), []);
        assert_eq!(service.viewed_folders_due(VIEW_RENEW_MS).len(), 1);
        service.views_unknown();
        let told = service.viewed_folders_due(VIEW_RENEW_MS);
        assert_eq!(told.len(), 1, "another engine was never told");
        service.views_not_taken(&told, VIEW_RENEW_MS);
        assert_eq!(service.viewed_folders_due(VIEW_RENEW_MS + VIEW_RETRY_MS - 1), []);
        assert_eq!(service.viewed_folders_due(VIEW_RENEW_MS + VIEW_RETRY_MS), told, "until the engine took it");
        assert_eq!(service.viewed_folders_due(2 * VIEW_RENEW_MS), []);
        service.handle(detach(2)).unwrap();
        assert!(!report("evt_6", "/repo/e.txt"), "nothing is kept of a folder nobody shows");
        assert_eq!((service.take_folder_news(&id), service.viewed_folders_due(u64::MAX)), (None, Vec::new()));
        // Opened again it is another workspace, told of at once and with nothing left of the first.
        let again = attach(&service, "/repo", 1);
        assert_eq!((service.take_folder_news(&again), service.viewed_folders_due(VIEW_RENEW_MS).len()), (None, 1));
    }

    /// The text of `key` as `window` shows it, when it is not in the file.
    fn unsaved(service: &WorkspaceService<Adapter>, window: u64, key: &DraftKey) -> Option<String> {
        let text = service.with_work(WindowId::new(window), |work| work.unsaved(key));
        text.map(|text| String::from_utf8(text).unwrap())
    }

    #[test]
    fn what_was_typed_in_a_window_that_closed_waits_for_one_that_shows_the_file() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let directory = CanonicalDirectory::new("/repo").unwrap();
        let key = |path: &str| DraftKey { directory: directory.clone(), path: String::from(path) };
        let types = |window: u64, path: &str, text: &str| {
            let mut draft = FileDraft::open(b"a".to_vec()).unwrap();
            draft.type_line(text);
            service.with_work(WindowId::new(window), |work| work.drafts.insert(key(path), draft));
        };
        let close = |window| drop(service.handle(Command::CloseWindow { window: WindowId::new(window) }).unwrap());
        let takes_up = |window, path: &str| service.take_up(WindowId::new(window), &key(path));
        types(1, "a.txt", "of the first");
        types(1, "b.txt", "a");
        types(2, "a.txt", "of the second");
        assert!(!takes_up(3, "a.txt"), "both windows are there");
        close(1);
        assert_eq!(service.left_in(&directory), [String::from("a.txt")].into(), "nothing was typed in the other one");
        assert!(!takes_up(2, "a.txt"), "it has its own");
        close(2);
        // Two texts of one file: one after the other.
        assert!(takes_up(3, "a.txt") && !takes_up(3, "a.txt"));
        assert_eq!(unsaved(&service, 3, &key("a.txt")).as_deref(), Some("of the second"));
        assert!(takes_up(4, "a.txt"));
        assert_eq!(unsaved(&service, 4, &key("a.txt")).as_deref(), Some("of the first"));
        assert!(!takes_up(5, "a.txt") && service.left_in(&directory).is_empty());
    }

    /// A window that types "b" in a file and saves it, with another file open that nothing was typed in.
    fn saving(service: &WorkspaceService<Adapter>, window: WindowId) -> (DraftKey, FileSave, String) {
        let key = |path: &str| DraftKey { directory: CanonicalDirectory::new("/repo").unwrap(), path: path.to_owned() };
        let (file, mut typed) = (key("a.txt"), String::from("/repo"));
        let save = service.with_work(window, |work| {
            work.begin_edit(&key("b.txt"), FileDraft::open(b"a".to_vec()).unwrap(), &mut typed);
            work.begin_edit(&file, FileDraft::open(b"a".to_vec()).unwrap(), &mut typed);
            work.type_line("b");
            work.start_save(&file, false).unwrap()
        });
        (file, save, String::from("b"))
    }

    #[test]
    fn an_edit_ends_with_its_save_unless_more_was_typed_or_it_is_not_in_the_file() {
        let full = SaveOutcome::Refused(FileError::Full);
        for (outcome, more, error, is_over) in [
            (SaveOutcome::saved(), None, None, true),
            (SaveOutcome::saved(), Some("bc"), None, false),
            (full, None, Some(FileError::Full), false),
        ] {
            let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
            let window = WindowId::new(1);
            let (key, save, mut typed) = saving(&service, window);
            if let Some(more) = more {
                typed = more.to_owned();
                service.with_work(window, |work| work.type_line(more));
            }
            let said = typed.clone();
            assert_eq!(service.save_ended(window, save, outcome, &mut typed), error);
            assert_eq!(service.with_work(window, |work| work.drafts.contains_key(&key)), !is_over);
            assert_eq!(typed, if is_over { "/repo" } else { said.as_str() }, "the page has its line back");
        }
    }

    #[test]
    fn a_save_that_ends_after_its_window_closed_leaves_only_what_is_not_in_the_file() {
        for (outcome, is_kept) in [
            (Some(SaveOutcome::saved()), false),
            (Some(SaveOutcome::Refused(FileError::Full)), true),
            // It never left the window.
            (None, true),
        ] {
            let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
            let window = WindowId::new(1);
            let (key, save, mut typed) = saving(&service, window);
            service.handle(Command::CloseWindow { window }).unwrap();
            assert!(!service.take_up(WindowId::new(2), &key), "nobody knows yet what is in the file");
            match outcome {
                Some(outcome) => assert_eq!(service.save_ended(window, save, outcome, &mut typed), None),
                None => service.save_not_sent(window, &key),
            }
            let left = is_kept.then(|| key.path.clone());
            assert_eq!(service.left_in(&key.directory), left.into_iter().collect(), "nothing was typed in the other");
            assert_eq!(service.take_up(WindowId::new(2), &key), is_kept);
            assert_eq!(unsaved(&service, 2, &key).is_some(), is_kept);
        }
    }

    #[test]
    fn what_a_window_works_on_is_its_own() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let key = DraftKey { directory: CanonicalDirectory::new("/repo").unwrap(), path: String::from("a.txt") };
        let (one, two) = (WindowId::new(1), WindowId::new(2));
        let mut draft = FileDraft::open(b"a".to_vec()).unwrap();
        draft.type_line("b");
        service.with_work(one, |work| work.drafts.insert(key.clone(), draft));
        let changed = |window| service.with_work(window, |work| work.is_changed(&key));
        assert_eq!((changed(one), changed(two)), (true, false));
    }

    /// The folder an attach landed in is told by the attach. A window may be shown its other folder right behind it,
    /// which parks this one, and the picture the outcome ends with names only what is open.
    #[test]
    fn an_attach_names_its_folder_though_the_window_is_shown_another_by_then() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let window = WindowId::new(1);
        let first = attach(&service, "/repo", 1);
        // An attach goes past the terminals between the registry and that picture.
        let terminals = service.terminals();
        let outcome = std::thread::scope(|scope| {
            let command = Command::Attach {
                owner: ServerOwner::Managed,
                endpoint: None,
                directory: String::from("/next"),
                window,
            };
            let next = scope.spawn(|| service.handle(command));
            while service.snapshot().open.len() < 2 {
                std::thread::yield_now();
            }
            service.registry().switch_active(&first, window).unwrap();
            drop(terminals);
            next.join().unwrap().unwrap()
        });
        let attached = outcome.attached.unwrap();
        assert!(outcome.snapshot.open.iter().all(|open| open.id != attached.workspace));
        assert_eq!(attached.directory.as_str(), "/next");
        service.handle(Command::SwitchActive { workspace: attached.workspace, window }).unwrap();
        assert_eq!(service.snapshot().open.len(), 1);
    }

    #[test]
    fn what_a_window_left_running_is_heard_until_it_leaves_the_folder_for_good() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let (window, lease_id) = (WindowId::new(1), LeaseId::new(5));
        let left = attach(&service, "/repo", 1);
        let lease =
            ResourceLease { lease_id, owner: LeaseOwner::Window { id: window }, generation: LeaseGeneration::new(1) };
        service.handle(Command::AcquireLease { workspace: left.clone(), lease }).unwrap();
        let wrote = |bytes: &[u8]| service.with_terminal(lease_id, |screen| screen.feed(bytes)).is_some();
        let text = || service.terminal(lease_id).map(|shown| shown.view.text());
        assert!(wrote(b"before "));
        let next = attach(&service, "/next", 1);
        service.handle(Command::SwitchActive { workspace: next.clone(), window }).unwrap();
        service.with_work(window, |work| work.parked.insert(left.clone(), ParkedPage::default()));

        assert!(wrote(b"and after"));
        assert_eq!(text().as_deref(), Some("before and after"));
        assert_eq!(service.viewed_folders_due(0).len(), 1, "the engine of a folder nobody shows may rest");
        assert_eq!(attach(&service, "/repo", 1), left);
        service.handle(Command::SwitchActive { workspace: left.clone(), window }).unwrap();
        assert!(service.ports.released.lock().unwrap().is_empty());

        service.handle(Command::Detach { workspace: left.clone(), window }).unwrap();
        assert_eq!(*service.ports.released.lock().unwrap(), [lease_id]);
        assert!(!wrote(b"late") && text().is_none());
        assert!(service.with_work(window, |work| work.parked.is_empty()));
    }

    #[test]
    fn a_full_tree_grows_with_the_folder_that_asks_for_more() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let id = attach(&service, "/repo", 1);
        attach(&service, "/repo", 2);
        let loads_more = |rows| {
            service.with_tree_limits(&id, |limits| {
                limits.ask_more(String::from("src"), rows);
                (limits.folders["src"], limits.rows)
            })
        };
        let next = loads_more(FOLDER_ENTRIES);
        assert_eq!(next, Ok((2 * FOLDER_ENTRIES, TREE_ROWS)), "the tree has room for the next batch");
        // Whoever loaded them is gone, and the other window goes on from there, also when it was away.
        service.handle(Command::CloseWindow { window: WindowId::new(1) }).unwrap();
        let other = attach(&service, "/other", 2);
        service.handle(Command::SwitchActive { workspace: other, window: WindowId::new(2) }).unwrap();
        assert_eq!(attach(&service, "/repo", 2), id);
        assert_eq!(loads_more(TREE_ROWS), Ok((3 * FOLDER_ENTRIES, 2 * TREE_ROWS)));

        service.handle(Command::CloseWindow { window: WindowId::new(2) }).unwrap();
        let again = attach(&service, "/repo", 3);
        assert_eq!(service.with_tree_limits(&again, |limits| limits.clone()), Ok(TreeLimits::default()));
    }

    #[test]
    fn the_last_folder_is_stored_once_per_change_and_restored_only_before_another_one() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let folder = CanonicalDirectory::new("/repo").unwrap();
        let stored = Some(folder.clone());
        assert_eq!(service.take_unstored_folder(), None);
        assert!(service.start_restoring() && !service.start_restoring());

        service.last_folder_is(folder.clone());
        assert_eq!((service.take_unstored_folder(), service.take_unstored_folder()), (Some(stored.clone()), None));
        // It could not be written yet, and meanwhile the user closed it.
        service.folder_closed(&folder);
        service.keep_unstored_folder(stored);
        assert_eq!(service.take_unstored_folder(), Some(None));
        service.keep_unstored_folder(None);
        assert_eq!(service.take_unstored_folder(), Some(None));

        let opened = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        opened.last_folder_is(folder);
        assert!(!opened.start_restoring(), "what the user opened is not replaced by an earlier folder");
    }

    #[test]
    fn a_new_window_begins_where_the_start_or_the_user_said_and_else_where_the_last_run_was() {
        let folder = |path: &str| CanonicalDirectory::new(path).unwrap();
        let start = |named| WorkspaceService::new(Adapter::default(), IdentityOptions::default()).starting_in(named);
        let named = start(Some(folder("/named")));
        assert_eq!(named.first_folder(), Some((folder("/named"), true)));
        assert!(!named.start_restoring(), "nobody asked for the one of the last run");
        // Named through a link it is the folder that the link leads to.
        let named = start(Some(folder("/link")));
        attach(&named, "/link", 1);
        assert_eq!(named.first_folder(), Some((folder("/repo"), true)));
        named.folder_closed(&folder("/repo"));
        assert_eq!((named.first_folder(), named.take_unstored_folder()), (None, Some(None)));

        let service = start(None);
        assert!(service.start_restoring());
        assert_eq!(service.first_folder(), None);
        service.folder_restored(&folder("/last"));
        assert_eq!(service.first_folder(), Some((folder("/last"), false)), "which nobody named in this run");
        service.folder_chosen(folder("/chosen"));
        service.folder_restored(&folder("/last"));
        assert_eq!(service.first_folder(), Some((folder("/chosen"), true)));

        // Another folder is closed, and then that one.
        service.folder_closed(&folder("/last"));
        assert_eq!(service.first_folder(), Some((folder("/chosen"), true)));
        assert_eq!(service.take_unstored_folder(), Some(Some(folder("/chosen"))));
        service.folder_closed(&folder("/chosen"));
        assert_eq!((service.first_folder(), service.take_unstored_folder()), (None, Some(None)));
    }

    #[test]
    fn a_failed_adapter_release_is_reported_not_hidden() {
        let adapter = Adapter { refuse: Some(LeaseId::new(3)), ..Adapter::default() };
        let service = WorkspaceService::new(adapter, IdentityOptions::default());
        let id = attach(&service, "/repo", 1);
        let lease = ResourceLease {
            lease_id: LeaseId::new(3),
            owner: LeaseOwner::Window { id: WindowId::new(1) },
            generation: LeaseGeneration::new(4),
        };
        service.handle(Command::AcquireLease { workspace: id.clone(), lease }).unwrap();
        let outcome = service
            .handle(Command::ReleaseLease {
                workspace: id,
                lease: LeaseId::new(3),
                generation: LeaseGeneration::new(4),
            })
            .unwrap();
        assert_eq!(outcome.release_failures, [LeaseId::new(3)]);
    }

    #[test]
    fn an_unresolvable_directory_opens_nothing() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let command = Command::Attach {
            owner: ServerOwner::Managed,
            endpoint: None,
            directory: "relative".into(),
            window: WindowId::new(1),
        };
        assert_eq!(
            service.handle(command),
            Err(DomainError::Identity(IdentityError::Unresolvable(StorageFailure::NotAFile)))
        );
        assert!(service.snapshot().open.is_empty());
    }
}
