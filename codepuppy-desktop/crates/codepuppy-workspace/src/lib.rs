//! Workspace domain: project identity, memory projection, files, diffs and terminal leases
//! (writers `memory-projection`, `terminal-lease`). Design §4.2.
//!
//! Also the pure models the application shell drives: `codepuppy://` deep links and their
//! cold-start queue, first-run app state, and the data-clear quiescence state machine.
#![forbid(unsafe_code)]

mod app_state;
mod deeplink;
mod identity;
mod memory;
mod registry;
mod sha256;
mod terminal;

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

pub use work::{DRAFT_ROWS, DraftKey, FileDraft, ParkedPage, SaveState, TypedLine, WindowWork};

pub use app_state::{
    AppStateCommand, AppStateDocument, AppStateV1, AppStateVersion, ClearAbortReason, ClearError, ClearGeneration,
    ClearLevel, ClearPhase, ClearSubsystem, DataClearCoordinator, UnsupportedAppStateVersion, WipeAuthorization,
    decode_app_state, encode_app_state,
};
pub use deeplink::{
    DEEP_LINK_QUEUE_CAPACITY, DeepLinkError, DeepLinkQueue, DeepLinkRoute, ExtensionDeepLinkTab, Ingested,
    MAX_DEEP_LINK_BYTES, SettingsSectionId, parse_deep_link,
};
pub use identity::{
    DirectoryKey, DirectoryRequest, IdentityError, IdentityOptions, MAX_DISTRO_BYTES, PathNamespace, ServerTarget,
    WorkspaceFsPorts, WorkspaceLocation, WslLocation, parse_wsl_unc, resolve_location, wsl_unc_path,
};
pub use memory::{
    DecodedMemory, InjectedMemory, MAX_MEMORY_ENTRIES, MAX_MEMORY_ENTRY_BYTES, MAX_MEMORY_TEXT_BYTES,
    MEMORY_CONTEXT_DEFAULT_ITEMS, MEMORY_CONTEXT_DIR, MEMORY_CONTEXT_LIMIT_FILE, MEMORY_INJECTION_MAX_BYTES,
    MemoryCommitError, MemoryContextKey, MemoryDocument, MemoryEditOutcome, MemoryEntry, MemoryEntryId, MemoryError,
    MemoryInjection, MemoryPorts, MemoryProjection, MemoryScope, MemoryService, build_injection, decode_memory,
    encode_memory, memory_context_limit, memory_revision,
};
pub use registry::{Attached, FolderChange, FolderNews, Released, VIEW_RENEW_MS, VIEW_RETRY_MS, WorkspaceRegistry};
pub use terminal::{TERMINAL_LINE_CELLS, TERMINAL_LINES, TerminalText};

use codepuppy_contracts::entities::{
    CanonicalDirectory, ProjectId, ServerEndpoint, ServerOwner, WindowId, WorkspaceId,
};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, ResourceLease};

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

/// The folder the next start opens again.
#[derive(Debug, Default)]
struct LastFolder {
    /// What is still to be stored of it: a folder, or that there is none.
    unstored: Option<Option<CanonicalDirectory>>,
    /// Nobody opens the stored one again in this run.
    settled: bool,
}

/// Serial owner of the workspace registry. Identity resolution and lease release run outside
/// the registry lock, so an adapter call never blocks a reader of the registry.
pub struct WorkspaceService<P> {
    ports: P,
    options: IdentityOptions,
    registry: Mutex<WorkspaceRegistry>,
    /// What the terminals of held leases wrote; it goes with the lease.
    terminals: Mutex<BTreeMap<LeaseId, TerminalText>>,
    /// What each window is in the middle of on its workspace page; it goes with the window.
    work: Mutex<BTreeMap<WindowId, WindowWork>>,
    last: Mutex<LastFolder>,
}

impl<P> std::fmt::Debug for WorkspaceService<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceService").field("options", &self.options).finish_non_exhaustive()
    }
}

impl<P: Ports + WorkspaceFsPorts> WorkspaceService<P> {
    pub fn new(ports: P, options: IdentityOptions) -> Self {
        let (registry, terminals, work) = (Mutex::default(), Mutex::default(), Mutex::default());
        Self { ports, options, registry, terminals, work, last: Mutex::default() }
    }

    fn registry(&self) -> std::sync::MutexGuard<'_, WorkspaceRegistry> {
        // Every registry transition is applied whole before the guard drops.
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn terminals(&self) -> MutexGuard<'_, BTreeMap<LeaseId, TerminalText>> {
        self.terminals.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.registry().snapshot()
    }

    /// Adds what the terminal of `lease` wrote. `false` when no workspace holds the lease any more:
    /// late output of a closed terminal is dropped.
    pub fn terminal_wrote(&self, lease: LeaseId, bytes: &[u8]) -> bool {
        // The registry stays locked, so a release cannot come between the check and the text.
        let registry = self.registry();
        let held = registry.holds(lease);
        if held {
            self.terminals().entry(lease).or_default().feed(bytes);
        }
        held
    }

    /// The text of the terminal of `lease`; `None` while it wrote nothing or once it closed.
    pub fn terminal_text(&self, lease: LeaseId) -> Option<String> {
        self.terminals().get(&lease).map(TerminalText::text)
    }

    fn last(&self) -> MutexGuard<'_, LastFolder> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The user went to `folder`, or closed the last one they had open: the next start does as they
    /// did, and this run opens no earlier folder by itself any more.
    pub fn last_folder_is(&self, folder: Option<CanonicalDirectory>) {
        *self.last() = LastFolder { unstored: Some(folder), settled: true };
    }

    /// What is to be stored as the last folder, once for each change.
    pub fn take_unstored_folder(&self) -> Option<Option<CanonicalDirectory>> {
        self.last().unstored.take()
    }

    /// `folder` could not be handed over to be stored; a later one is not overwritten.
    pub fn keep_unstored_folder(&self, folder: Option<CanonicalDirectory>) {
        self.last().unstored.get_or_insert(folder);
    }

    /// Whether the stored folder is to be opened again now. True once, and never after a folder was
    /// opened another way.
    pub fn start_restoring(&self) -> bool {
        !std::mem::replace(&mut self.last().settled, true)
    }

    fn work(&self) -> MutexGuard<'_, BTreeMap<WindowId, WindowWork>> {
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets `act` read or change what `window` is in the middle of.
    pub fn with_work<R>(&self, window: WindowId, act: impl FnOnce(&mut WindowWork) -> R) -> R {
        act(self.work().entry(window).or_default())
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
                (Some(self.registry().attach(location, window)?), Released::default())
            }
            Command::SwitchActive { workspace, window } => (None, self.registry().switch_active(&workspace, window)?),
            Command::Detach { workspace, window } => {
                let released = self.registry().detach(&workspace, window)?;
                self.work().get_mut(&window).and_then(|work| work.parked.remove(&workspace));
                (None, released)
            }
            Command::CloseWindow { window } => {
                self.work().remove(&window);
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
                self.work().values_mut().for_each(|work| drop(work.parked.remove(&workspace)));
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
    use codepuppy_contracts::primitives::LeaseId;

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
    }

    /// The page of a workspace as the window left it for another one.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct ParkedPage {
        pub expanded_folders: BTreeSet<String>,
        pub folder_limits: BTreeMap<String, usize>,
        pub tree_row_limit: usize,
        pub selected_file: Option<String>,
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
        pub save: SaveState,
        /// It goes with the window's attachment to the workspace.
        pub parked: BTreeMap<WorkspaceId, ParkedPage>,
    }

    impl WindowWork {
        /// Whether the window still holds something of `key` that is not in the file.
        pub fn is_changed(&self, key: &DraftKey) -> bool {
            self.drafts.get(key).is_some_and(FileDraft::is_changed)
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
        base: Vec<u8>,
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
            let text = std::str::from_utf8(&base).ok().filter(|text| !text.contains('\0'))?;
            let line = |line: &str| {
                let end = ["\r\n", "\n"].into_iter().find(|end| line.ends_with(end)).unwrap_or_default();
                Line { text: line.strip_suffix(end).unwrap_or(line).to_owned(), end }
            };
            let mut lines: Vec<Line> = text.split_inclusive('\n').map(line).collect();
            if lines.is_empty() {
                lines.push(Line::default());
            }
            Some(Self { base, lines, selected: 0, first: 0 })
        }

        /// What the file held when the draft was made of it or last saved.
        pub fn base(&self) -> &[u8] {
            &self.base
        }

        /// What a save writes.
        pub fn bytes(&self) -> Vec<u8> {
            self.lines.iter().flat_map(|line| [line.text.as_bytes(), line.end.as_bytes()]).flatten().copied().collect()
        }

        pub fn is_changed(&self) -> bool {
            let mut rest = self.base.as_slice();
            for part in self.lines.iter().flat_map(|line| [line.text.as_bytes(), line.end.as_bytes()]) {
                let Some(left) = rest.strip_prefix(part) else { return true };
                rest = left;
            }
            !rest.is_empty()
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
            if let Some(line) = self.lines.get_mut(self.selected) {
                text.clone_into(&mut line.text);
            }
        }

        /// Adds an empty line below the one that is typed in, and types there.
        pub fn insert_below(&mut self) {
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
            if self.selected < self.lines.len() {
                self.lines.remove(self.selected);
            }
            if self.lines.is_empty() {
                self.lines.push(Line::default());
            }
            self.selected = self.selected.min(self.lines.len() - 1);
            self.first = self.first.min(self.selected);
        }

        /// The file now holds `saved`. What was typed since stays a change to it.
        pub fn rebase(&mut self, saved: Vec<u8>) {
            self.base = saved;
        }

        /// What a save would change, as one hunk without its surroundings: the lines of the file that go
        /// and those that come instead, `limit` of each at most.
        pub fn changed_lines(&self, limit: usize) -> (Vec<String>, Vec<String>) {
            let before = String::from_utf8_lossy(&self.base);
            let before: Vec<&str> = before.lines().collect();
            let after: Vec<&str> = self.lines.iter().map(|line| line.text.as_str()).collect();
            let head = before.iter().zip(&after).take_while(|(one, other)| one == other).count();
            let ends = before[head..].iter().rev().zip(after[head..].iter().rev());
            let tail = ends.take_while(|(one, other)| one == other).count();
            let part = |lines: &[&str]| {
                lines[head..lines.len() - tail].iter().take(limit).map(|line| (*line).to_owned()).collect()
            };
            (part(&before), part(&after))
        }
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    mod tests {
        use super::*;

        fn draft(text: &str) -> FileDraft {
            FileDraft::open(text.as_bytes().to_vec()).unwrap()
        }

        fn text(draft: &FileDraft) -> String {
            String::from_utf8(draft.bytes()).unwrap()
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
            assert_eq!(edited.changed_lines(10), (vec!["two".to_owned()], vec!["2".to_owned()]));
            edited.type_line("two");
            assert!(!edited.is_changed(), "typed back is no change");

            edited.select(9);
            assert_eq!(edited.selected(), 1, "there is no such line");
            edited.insert_below();
            edited.type_line("two and a half");
            assert_eq!(text(&edited), "one\r\ntwo\r\ntwo and a half\r\nthree");
            assert_eq!(edited.changed_lines(10), (Vec::new(), vec!["two and a half".to_owned()]));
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
        fn what_was_typed_after_a_save_began_is_still_a_change() {
            let mut edited = draft("one\n");
            edited.type_line("two");
            let saved = edited.bytes();
            edited.type_line("three");
            edited.rebase(saved);
            assert!(edited.is_changed());
            assert_eq!(edited.changed_lines(10), (vec!["two".to_owned()], vec!["three".to_owned()]));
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
    struct Adapter {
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
        assert!(!service.terminal_wrote(LeaseId::new(7), b"early"), "nothing holds the lease yet");
        let terminal = ResourceLease {
            lease_id: LeaseId::new(7),
            owner: LeaseOwner::Workspace { id: id.clone() },
            generation: LeaseGeneration::new(1),
        };
        service.handle(Command::AcquireLease { workspace: id.clone(), lease: terminal.clone() }).unwrap();
        let first = service.handle(Command::CloseWindow { window: WindowId::new(1) }).unwrap();
        assert!(first.released.is_empty());
        assert!(service.ports.released.lock().unwrap().is_empty());
        assert!(service.terminal_wrote(LeaseId::new(7), b"still here"));
        assert_eq!(service.terminal_text(LeaseId::new(7)).as_deref(), Some("still here"));
        let last = service.handle(Command::CloseWindow { window: WindowId::new(2) }).unwrap();
        assert_eq!(last.released, [terminal]);
        assert_eq!(last.closed, [id]);
        assert_eq!(*service.ports.released.lock().unwrap(), [LeaseId::new(7)]);
        assert!(!service.terminal_wrote(LeaseId::new(7), b"late"));
        assert_eq!(service.terminal_text(LeaseId::new(7)), None, "the text goes with the lease");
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

    #[test]
    fn what_a_window_works_on_is_its_own_and_goes_with_it() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let key = DraftKey { directory: CanonicalDirectory::new("/repo").unwrap(), path: String::from("a.txt") };
        let (one, two) = (WindowId::new(1), WindowId::new(2));
        let mut draft = FileDraft::open(b"a".to_vec()).unwrap();
        draft.type_line("b");
        service.with_work(one, |work| work.drafts.insert(key.clone(), draft));
        let changed = |window| service.with_work(window, |work| work.is_changed(&key));
        assert_eq!((changed(one), changed(two)), (true, false));
        service.handle(Command::CloseWindow { window: one }).unwrap();
        assert!(!changed(one));
    }

    #[test]
    fn what_a_window_left_running_is_heard_until_it_leaves_the_folder_for_good() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let (window, lease_id) = (WindowId::new(1), LeaseId::new(5));
        let left = attach(&service, "/repo", 1);
        let lease =
            ResourceLease { lease_id, owner: LeaseOwner::Window { id: window }, generation: LeaseGeneration::new(1) };
        service.handle(Command::AcquireLease { workspace: left.clone(), lease }).unwrap();
        assert!(service.terminal_wrote(lease_id, b"before "));
        let next = attach(&service, "/next", 1);
        service.handle(Command::SwitchActive { workspace: next.clone(), window }).unwrap();
        service.with_work(window, |work| work.parked.insert(left.clone(), ParkedPage::default()));

        assert!(service.terminal_wrote(lease_id, b"and after"));
        assert_eq!(service.terminal_text(lease_id).as_deref(), Some("before and after"));
        assert_eq!(service.viewed_folders_due(0).len(), 1, "the engine of a folder nobody shows may rest");
        assert_eq!(attach(&service, "/repo", 1), left);
        service.handle(Command::SwitchActive { workspace: left.clone(), window }).unwrap();
        assert!(service.ports.released.lock().unwrap().is_empty());

        service.handle(Command::Detach { workspace: left.clone(), window }).unwrap();
        assert_eq!(*service.ports.released.lock().unwrap(), [lease_id]);
        assert!(!service.terminal_wrote(lease_id, b"late") && service.terminal_text(lease_id).is_none());
        assert!(service.with_work(window, |work| work.parked.is_empty()));
    }

    #[test]
    fn the_last_folder_is_stored_once_per_change_and_restored_only_before_another_one() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let folder = |path: &str| Some(CanonicalDirectory::new(path).unwrap());
        assert_eq!(service.take_unstored_folder(), None);
        assert!(service.start_restoring() && !service.start_restoring());

        service.last_folder_is(folder("/repo"));
        assert_eq!((service.take_unstored_folder(), service.take_unstored_folder()), (Some(folder("/repo")), None));
        // It could not be written yet, and meanwhile the user closed it.
        service.last_folder_is(None);
        service.keep_unstored_folder(folder("/repo"));
        assert_eq!(service.take_unstored_folder(), Some(None));
        service.keep_unstored_folder(None);
        assert_eq!(service.take_unstored_folder(), Some(None));

        let opened = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        opened.last_folder_is(folder("/repo"));
        assert!(!opened.start_restoring(), "what the user opened is not replaced by an earlier folder");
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
