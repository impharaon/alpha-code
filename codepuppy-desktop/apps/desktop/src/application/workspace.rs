//! Workspace use cases: chats attach to workspaces, folders are chosen and closed, the workspace page
//! lists files and changes, terminals run under leases and previews follow their window.
//!
//! Everything that waits for the disk, git or a new process runs on the folder lane and is applied
//! when the lane is drained. A window without a folder stays without one: nothing here ever names
//! the data root, or any other folder, in its place.

use std::path::Path;
use std::time::Duration;

use codepuppy_contracts::storage::StorageFailure;
use codepuppy_platform::filesystem::{
    FOLDER_ENTRIES, GitChange, GitError, GitHunk, TREE_ROWS, TreeRow, WorkspaceGit, list_tree_with_limits,
};
use codepuppy_platform::pty::interactive_shell;
use codepuppy_platform::{ContainmentError, PtyError, PtySessionHandle, PtySize};
use codepuppy_ui::Message;
use codepuppy_workspace::{CommandOutcome, DomainError, IdentityError};
use feature_workspace::{ChangeAction, WorkspaceTab};

use super::*;
use crate::windows::WorkspaceWindow;

/// Size a terminal starts with. The page wraps what it shows, so this is only what programs are told.
const TERMINAL_SIZE: PtySize = PtySize { columns: 120, rows: 30 };
/// How long what runs in a terminal may take to end once the host gives the terminal back itself.
const TERMINAL_GRACE: Duration = Duration::from_secs(2);

/// One look at a workspace's folder: its tree, or its changes with the diff of one of them.
enum Look {
    Tree { expanded: BTreeSet<String>, limits: TreeLimits },
    Changes { selected: Option<String> },
}

/// How much of a workspace's tree its windows asked for: entries of long folders, and rows of all.
struct TreeLimits {
    folders: BTreeMap<String, usize>,
    rows: usize,
}

/// What a look found; a part that could not be read leaves what the page already shows.
enum Found {
    Tree(Result<Vec<TreeRow>, ContainmentError>),
    Changes(Result<ChangesFound, GitError>),
}

/// The changed files, and the path and diff of the one asked for while it is among them.
#[derive(Default)]
struct ChangesFound {
    changes: Vec<GitChange>,
    shown: Option<(String, Vec<GitHunk>)>,
}

impl Look {
    fn run(self, root: &CanonicalDirectory) -> Found {
        match self {
            Self::Tree { expanded, limits } => {
                Found::Tree(list_tree_with_limits(root, &expanded, &limits.folders, limits.rows))
            }
            Self::Changes { selected } => Found::Changes(Self::changes(root, selected)),
        }
    }

    fn changes(root: &CanonicalDirectory, selected: Option<String>) -> Result<ChangesFound, GitError> {
        let git = match WorkspaceGit::new(root.clone()) {
            // A folder without version control has no changes to show.
            Err(GitError::Missing) => return Ok(ChangesFound::default()),
            git => git?,
        };
        let changes = match git.changes() {
            Err(GitError::NoRepository) => return Ok(ChangesFound::default()),
            changes => changes?,
        };
        let shown = selected.filter(|selected| changes.iter().any(|change| change.path == *selected));
        let shown = shown.map(|path| git.hunks(&path).map(|hunks| (path, hunks))).transpose()?;
        Ok(ChangesFound { changes, shown })
    }
}

/// A folder that cannot be listed: the user may lack access to it, or it has gone and another one has
/// to be chosen.
fn unlisted(error: ContainmentError) -> HostError {
    match error {
        ContainmentError::Io(std::io::ErrorKind::PermissionDenied) => {
            HostError::OperationRefused(Message::WorkspaceAuthorizationRequired)
        }
        _ => HostError::NoWorkspace,
    }
}

/// The catalogue has no text of its own for git or a terminal; these say what happened to the press.
const NOT_DONE: HostError = HostError::OperationRefused(Message::AutomationRunFailed);
const NOT_SAVED: HostError = HostError::OperationRefused(Message::SettingsErrorWriteFailed);

impl HostCore {
    /// Attaches `window` to the workspace of `directory` on this thread.
    pub(super) fn attach(
        &self,
        directory: &CanonicalDirectory,
        window: WindowId,
    ) -> Result<(WorkspaceId, CanonicalDirectory), HostError> {
        let attached = attach_window(&self.workspace.service, directory, window);
        self.sync_roots();
        attached
    }

    /// Takes a closed `window` out of every workspace; the domain takes back the leases it held.
    pub(super) fn leave_workspaces(&mut self, window: WindowId) {
        // Detaching a closed window from every workspace cannot fail.
        if let Ok(outcome) = self.workspace.service.handle(WorkspaceCommand::CloseWindow { window }) {
            self.forget_released(&outcome);
        }
        self.sync_roots();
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
            let Some(directory) = next.folder().filter(|_| staged) else {
                if let Some(Opening::Link(route)) = state.opening.pop_front() {
                    self.land(window, &route);
                }
                continue;
            };
            let service = Arc::clone(&self.workspace.service);
            let lookup = move || HostOutcome::Folder(attach_window(&service, &directory, window));
            match self.queue_job(Some(window), HostJob::Folder, lookup) {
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
    pub(super) fn folder_found(
        &mut self,
        window: WindowId,
        found: Result<(WorkspaceId, CanonicalDirectory), HostError>,
    ) {
        self.folder_settled(window, found);
        self.open_waiting(window);
    }

    fn folder_settled(&mut self, window: WindowId, found: Result<(WorkspaceId, CanonicalDirectory), HostError>) {
        let Some(state) = self.windows.get_mut(&window) else {
            // The window closed during the lookup, which attached it all the same.
            return self.leave_workspaces(window);
        };
        state.looking_up = false;
        let asked = state.opening.pop_front();
        self.sync_roots();
        match (asked, found) {
            (Some(Opening::Folder(_)), Ok((workspace, directory))) => {
                self.enter_chat(window, workspace, directory, None);
            }
            (Some(Opening::Link(route)), Ok(folder)) => {
                self.arrive(window, &route, Some(folder));
            }
            // Nothing was waiting for the answer of a link any more, so the window says it.
            (Some(Opening::Link(_)), Err(error)) => {
                if let Some(state) = self.windows.get_mut(&window) {
                    state.job_error = Some(error);
                }
            }
            // The window starts without a folder and offers to choose one.
            (Some(Opening::Folder(_)), Err(_)) | (None, _) => {}
        }
        self.generation += 1;
    }

    /// Shares the open workspaces with the preview authority and the approval check.
    pub(super) fn sync_roots(&self) {
        let open = self.workspace.service.snapshot().open;
        self.workspace.roots.replace(open.into_iter().map(|open| (open.id, open.directory)));
    }

    /// Applies a preview command and keeps the effects for the native view and read adapters. An
    /// authorised workspace file is read through the preview reader, on the background worker, and a
    /// text of a message from the timeline that has it; every other effect is left for its adapter.
    pub(super) fn preview(
        &mut self,
        command: codepuppy_preview::Command,
    ) -> Result<codepuppy_preview::Outcome, HostError> {
        let outcome = self.apply_preview(command)?;
        let mut failed = Vec::new();
        let mut texts = Vec::new();
        for effect in &outcome.effects {
            // Only a part of a message has such a text; the authority is asked about nothing else again.
            if let codepuppy_preview::Effect::Fetch { window, request, grant } = effect
                && let Some(text) = self.message_text(&grant.resource)
                && self.previews.authority.authorise(&grant.resource, &grant.fence).is_err()
            {
                texts.push((*window, *request, text.to_owned()));
                continue;
            }
            match (effect, self.previews.reader.clone()) {
                (codepuppy_preview::Effect::Fetch { window, request, grant }, Some(reader))
                    if grant.location.is_some()
                        && matches!(grant.resource, PreviewResourceRef::WorkspaceFile { .. }) =>
                {
                    let (window, request, grant) = (*window, *request, grant.clone());
                    let read = move || HostOutcome::PreviewRead { window, request, read: reader.read_chunks(&grant) };
                    // A read the background lane cannot take now fails at once; the pane says so.
                    let job = HostJob::PreviewRead { window, request };
                    if self.submit_job(Some(window), job, read).is_err() {
                        failed.push(codepuppy_preview::Command::FetchFailed { window, request });
                    }
                }
                (codepuppy_preview::Effect::ConvertOffice(job), Some(_)) => {
                    let (window, request) = (job.window, job.request);
                    if self.convert_document(job.clone()).is_err() {
                        failed.push(codepuppy_preview::Command::OfficeFailed { window, request });
                    }
                }
                (other, _) => self.previews.effects.push(other.clone()),
            }
        }
        let delivered = texts.into_iter().flat_map(|(window, request, text)| {
            let bytes = text.into_bytes();
            [
                codepuppy_preview::Command::ChunkArrived { window, request, index: 0, bytes },
                codepuppy_preview::Command::FetchFinished { window, request },
            ]
        });
        for next in failed.into_iter().chain(delivered) {
            if let Ok(next) = self.apply_preview(next) {
                self.previews.effects.extend(next.effects);
            }
        }
        self.generation += 1;
        Ok(outcome)
    }

    /// Converts a verified document into its pages on the folder lane. A pane that shows something
    /// else by then ignores what comes back, and the job itself stops early.
    fn convert_document(&mut self, job: codepuppy_preview::OfficeConversionJob) -> Result<(), TaskSubmitError> {
        let (window, request, source_digest) = (job.window, job.request, job.source_digest);
        let source = self.previews.service.document(&source_digest);
        let failed = codepuppy_preview::Command::OfficeFailed { window, request };
        let ended = failed.clone();
        let put_back = move |core: &mut HostCore, _: &ReceiptTag| drop(core.preview(ended));
        let convert = move || -> HostApply {
            let converted = source.and_then(|source| codepuppy_preview::convert_office(&job, &source).ok());
            let answer = converted.map_or(failed, |converted| codepuppy_preview::Command::OfficePagesArrived {
                window,
                request,
                source_digest,
                pages: converted.pages,
                advisories: converted.advisories,
                finished: true,
            });
            Box::new(move |core, _, _| core.preview(answer).err())
        };
        self.submit_lane_work_or(Some(window), LaneName::Folder, put_back, convert)
    }

    fn apply_preview(
        &mut self,
        command: codepuppy_preview::Command,
    ) -> Result<codepuppy_preview::Outcome, codepuppy_preview::DomainError> {
        let (session, reports) = (self.session.snapshot(), self.automation.reports.as_slice());
        let ports = MessageTexts { granted: self.previews.authority.as_ref(), session, reports };
        self.previews.service.apply(command, &ports)
    }

    /// The text part of a message `resource` names, if the host holds it.
    pub(super) fn message_text(&self, resource: &PreviewResourceRef) -> Option<&str> {
        message_text(self.session.snapshot(), &self.automation.reports, resource)
    }

    pub(super) fn workspace_page_props(&self, window: WindowId, state: &WindowState) -> feature_workspace::ViewProps {
        let chat = state.chat.as_ref();
        // A window has the folder of its chat or the one it is just opening, and otherwise none.
        let opening = || state.opening.front().and_then(Opening::folder);
        let directory = chat.map(|chat| chat.directory.clone()).or_else(opening);
        let facts = chat.and_then(|chat| self.workspace.facts.get(&chat.workspace));
        let terminals = chat.map(|chat| self.terminals_of(window, &chat.workspace)).unwrap_or_default();
        let pane = self.previews.service.pane(window);
        let sources = WorkspaceSources { facts, terminals: &terminals, running: &self.workspace.running_terminals };
        let mut props =
            workspace_binding::page_props(directory.as_ref(), &state.workspace_view, sources, pane.as_ref());
        props.terminal_output = props.selected_terminal.and_then(|lease| self.workspace.service.terminal_text(lease));
        props.typed.clone_from(&state.workspace_folder_input);
        props
    }

    /// The workspace page a press in `window` was made on, and whether the window is still in its
    /// folder. Rows that another window or a listing moved since are not the ones pressed. `None`
    /// before the page was ever drawn.
    fn pressed_page(&self, window: WindowId) -> Result<Option<(feature_workspace::ViewProps, bool)>, HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        if !state.links_ready {
            // Without a first frame there is no drawn page: the call itself is about the live one.
            return Ok(Some((self.workspace_page_props(window, state), true)));
        }
        let presented = || state.presented.as_ref().and_then(|presented| presented.workspace.as_ref());
        let Some(drawn) = state.workspace_on_screen.as_ref().or_else(presented) else { return Ok(None) };
        let stays = drawn.workspace.as_ref() == state.chat.as_ref().map(|chat| &chat.workspace);
        // Typed text is the window's alone, up to the last key.
        let typed = state.workspace_folder_input.clone();
        Ok(Some((feature_workspace::ViewProps { typed, ..drawn.props.clone() }, stays)))
    }

    /// Switches `window` to a chat in `workspace`, which it is attached to: the session `session`
    /// (`None` is the new-chat slot). Leaving a workspace detaches the window from it; the drafts it
    /// left behind stay with their own keys, and the preview pane follows the window into its new
    /// workspace.
    pub(super) fn enter_chat(
        &mut self,
        window: WindowId,
        workspace: WorkspaceId,
        directory: CanonicalDirectory,
        session: Option<SessionId>,
    ) {
        let Some(current) = self.windows.get(&window).map(|state| state.chat.clone()) else { return };
        let moved = current.as_ref().is_none_or(|chat| chat.workspace != workspace);
        if let Some(previous) = current.filter(|chat| chat.workspace != workspace) {
            // Leaving a workspace the window was attached to cannot fail for an attached window.
            let detach = WorkspaceCommand::Detach { workspace: previous.workspace, window };
            if let Ok(outcome) = self.workspace.service.handle(detach) {
                self.forget_released(&outcome);
            }
            self.sync_roots();
        }
        if let Some(state) = self.windows.get_mut(&window) {
            if moved {
                // What was opened and selected names files and terminals of the folder it left.
                state.workspace_view = WorkspaceWindow { tab: state.workspace_view.tab, ..Default::default() };
                state.workspace_folder_input.clear();
            }
            state.chat = Some(ChatSlot { workspace: workspace.clone(), directory, session });
        }
        if moved {
            // What the pane shows is authorised again in the workspace the window is in now; a file
            // of the one it left is blocked by the preview domain itself.
            let changed = codepuppy_preview::Command::WorkspaceChanged { window, workspace: Some(workspace) };
            self.preview(changed).ok();
        }
    }

    /// Leases a workspace released belong to no window any more, and a workspace that closed with its
    /// last window has no files and changes to show: opened again it is a new one.
    fn forget_released(&mut self, outcome: &CommandOutcome) {
        for lease in &outcome.released {
            self.windows.lease_released(lease);
            self.workspace.running_terminals.remove(&lease.lease_id);
        }
        for closed in &outcome.closed {
            self.workspace.facts.remove(closed);
        }
    }

    /// The window's workspace page state, for a window that is open.
    fn workspace_window(&mut self, window: WindowId) -> Result<&mut WorkspaceWindow, HostError> {
        self.windows.get_mut(&window).map(|state| &mut state.workspace_view).ok_or(HostError::UnknownWindow)
    }

    fn chat_of(&self, window: WindowId) -> Result<ChatSlot, HostError> {
        self.windows.get(&window).and_then(|state| state.chat.clone()).ok_or(HostError::NoWorkspace)
    }

    /// Shows the page where a folder is chosen; there, opens the one already typed.
    fn choose_directory(&mut self, window: WindowId) -> Result<(), HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        if state.summary.surface != Surface::Workspace {
            self.switch_surface(window, Surface::Workspace);
            return Ok(());
        }
        // With a folder open the typed line belongs to its terminal; the folder is closed first.
        if state.chat.is_some() {
            return Ok(());
        }
        let typed = state.workspace_folder_input.trim().to_owned();
        if typed.is_empty() { Err(HostError::NoWorkspace) } else { self.open_directory(window, typed) }
    }

    /// Opens the folder at the typed `path` in `window`. Until it is found, and when it is not, the
    /// window keeps what it shows and what was typed.
    fn open_directory(&mut self, window: WindowId, path: String) -> Result<(), HostError> {
        let service = Arc::clone(&self.workspace.service);
        let lookup = move || -> HostApply {
            let found = attach_typed(&service, &path, window);
            Box::new(move |core, _, _| core.directory_found(window, found))
        };
        Ok(self.submit_lane_work(Some(window), LaneName::Folder, lookup)?)
    }

    fn directory_found(
        &mut self,
        window: WindowId,
        found: Result<(WorkspaceId, CanonicalDirectory), HostError>,
    ) -> Option<HostError> {
        let (workspace, directory) = match found {
            Ok(found) => found,
            Err(error) => return Some(error),
        };
        self.sync_roots();
        let Some(state) = self.windows.get(&window) else {
            // The window closed during the lookup, which attached it all the same.
            self.leave_workspaces(window);
            return None;
        };
        // New windows start in the folder chosen last.
        self.workspace.default_directory = Some(directory.clone());
        if state.chat.as_ref().is_none_or(|chat| chat.workspace != workspace) {
            self.enter_chat(window, workspace, directory, None);
        }
        None
    }

    /// Takes `window` out of its folder. It then has none, as before one was chosen, and shows nothing
    /// of the one it left; the terminals it opened there end.
    fn close_workspace(&mut self, window: WindowId) -> Result<(), HostError> {
        let chat = self.chat_of(window)?;
        let detach = WorkspaceCommand::Detach { workspace: chat.workspace, window };
        let outcome = self.workspace.service.handle(detach)?;
        self.forget_released(&outcome);
        self.sync_roots();
        // A folder closed everywhere is not where the next window should start.
        if !outcome.closed.is_empty() && self.workspace.default_directory.as_ref() == Some(&chat.directory) {
            self.workspace.default_directory = None;
        }
        if let Some(state) = self.windows.get_mut(&window) {
            state.chat = None;
            state.workspace_view = WorkspaceWindow::default();
            state.workspace_folder_input.clear();
        }
        self.preview(codepuppy_preview::Command::WorkspaceChanged { window, workspace: None })?;
        self.preview(codepuppy_preview::Command::Close { window })?;
        if outcome.release_failures.is_empty() { Ok(()) } else { Err(DomainError::ReleaseFailed.into()) }
    }

    /// Reads the part of the folder that `window`'s tab shows again, off the frame.
    fn look_again(&mut self, window: WindowId) -> Result<(), HostError> {
        let (chat, look) = self.look_of(window)?;
        let read = move || -> HostApply {
            let found = look.run(&chat.directory);
            Box::new(move |core, _, _| core.show_found(&chat.workspace, found))
        };
        Ok(self.submit_lane_work(Some(window), LaneName::Folder, read)?)
    }

    fn look_of(&self, window: WindowId) -> Result<(ChatSlot, Look), HostError> {
        let chat = self.chat_of(window)?;
        let view = &self.windows.get(&window).ok_or(HostError::UnknownWindow)?.workspace_view;
        let look = match view.tab {
            WorkspaceTab::Changes => Look::Changes { selected: view.selected_change.clone() },
            // One listing serves every window of the workspace, whatever each of them opened.
            WorkspaceTab::Files => {
                let opened = self.views_of(&chat.workspace).flat_map(|view| &view.expanded_folders);
                Look::Tree { expanded: opened.cloned().collect(), limits: self.tree_limits(&chat.workspace) }
            }
        };
        Ok((chat, look))
    }

    /// The page state of every window in `workspace`.
    fn views_of(&self, workspace: &WorkspaceId) -> impl Iterator<Item = &WorkspaceWindow> {
        let shares = move |state: &&WindowState| state.chat.as_ref().is_some_and(|chat| chat.workspace == *workspace);
        self.windows.values().filter(shares).map(|state| &state.workspace_view)
    }

    /// The most any window of `workspace` asked for.
    fn tree_limits(&self, workspace: &WorkspaceId) -> TreeLimits {
        let mut limits = TreeLimits { folders: BTreeMap::new(), rows: TREE_ROWS };
        for view in self.views_of(workspace) {
            limits.rows = limits.rows.max(view.tree_row_limit);
            for (folder, entries) in &view.folder_limits {
                let most = limits.folders.entry(folder.clone()).or_default();
                *most = (*most).max(*entries);
            }
        }
        limits
    }

    /// Lists the next batch of `folder`, going on from what the windows of the workspace share now.
    fn load_more_files(&mut self, window: WindowId, folder: String) -> Result<(), HostError> {
        let workspace = self.chat_of(window)?.workspace;
        let limits = self.tree_limits(&workspace);
        let listed = self.workspace.facts.get(&workspace).map_or(0, |facts| facts.files.len());
        let entries = limits.folders.get(&folder).copied().unwrap_or(FOLDER_ENTRIES);
        let view = self.workspace_window(window)?;
        view.folder_limits.insert(folder, entries.saturating_add(FOLDER_ENTRIES));
        if listed >= limits.rows {
            view.tree_row_limit = limits.rows.saturating_add(TREE_ROWS);
        }
        self.look_again(window)
    }

    /// Keeps what a look found while its workspace is still open.
    fn show_found(&mut self, workspace: &WorkspaceId, found: Found) -> Option<HostError> {
        let open = self.workspace.service.snapshot().open.iter().any(|open| open.id == *workspace);
        if !open {
            return None;
        }
        let facts = self.workspace.facts.entry(workspace.clone()).or_default();
        match found {
            Found::Tree(Ok(rows)) => facts.files = workspace_binding::tree_items(rows),
            Found::Tree(Err(error)) => return Some(unlisted(error)),
            Found::Changes(Ok(ChangesFound { changes, shown })) => {
                facts.changes = workspace_binding::change_items(changes);
                // A diff kept for a file that changed since would show what is no longer there.
                facts.hunks =
                    shown.map(|(path, hunks)| (path, workspace_binding::hunk_items(hunks))).into_iter().collect();
            }
            Found::Changes(Err(_)) => return Some(NOT_DONE),
        }
        None
    }

    /// Opens, stages or puts back one changed file. The list and the diff are read again afterwards,
    /// whether or not git agreed.
    fn change_file(&mut self, window: WindowId, path: String, action: ChangeAction) -> Result<(), HostError> {
        let chat = self.chat_of(window)?;
        let view = self.workspace_window(window)?;
        view.selected_change = Some(path.clone());
        let look = Look::Changes { selected: Some(path.clone()) };
        if action == ChangeAction::Open {
            let shown = self.workspace.facts.get(&chat.workspace);
            let deleted = shown.is_some_and(|facts| {
                let is_deleted = |change: &feature_workspace::ChangedFileView| {
                    change.path == path && change.kind == feature_workspace::ChangeKind::Deleted
                };
                facts.changes.iter().any(is_deleted)
            });
            // Only the diff can show a file that is not there any more.
            if !deleted {
                self.open_file(window, chat.workspace.clone(), path)?;
            }
            let read = move || -> HostApply {
                let found = look.run(&chat.directory);
                Box::new(move |core, _, _| core.show_found(&chat.workspace, found))
            };
            return Ok(self.submit_lane_work(Some(window), LaneName::Folder, read)?);
        }
        let change = move || -> HostApply {
            let git = WorkspaceGit::new(chat.directory.clone());
            let done = git.and_then(|git| match action {
                ChangeAction::Stage | ChangeAction::Open => git.stage(&path),
                ChangeAction::Revert => git.revert(&path),
            });
            let found = look.run(&chat.directory);
            Box::new(move |core, _, _| {
                let shown = core.show_found(&chat.workspace, found);
                if done.is_ok() && action == ChangeAction::Revert {
                    core.read_file_again(&chat.workspace, &path);
                }
                done.err().map(|_| NOT_SAVED).or(shown)
            })
        };
        Ok(self.submit_lane_work(Some(window), LaneName::Folder, change)?)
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

    /// Reads a file the desktop itself changed again in every pane that shows it.
    fn read_file_again(&mut self, workspace: &WorkspaceId, path: &str) {
        for window in self.windows.ids() {
            let shows = |pane: &codepuppy_preview::PaneSnapshot| {
                matches!(
                    pane.current().map(|shown| &shown.resource),
                    Some(PreviewResourceRef::WorkspaceFile { workspace_id, relative_path })
                        if workspace_id == workspace && relative_path == path
                )
            };
            if self.previews.service.pane(window).as_ref().is_some_and(shows) {
                self.open_file(window, workspace.clone(), path.to_owned()).ok();
            }
        }
    }

    /// Leases a terminal to `window` and starts a shell under it in the workspace's folder. Without a
    /// backend the lease stands alone and the page says that nothing runs.
    fn new_terminal(&mut self, window: WindowId) -> Result<(), HostError> {
        let chat = self.chat_of(window)?;
        let lease = ResourceLease {
            lease_id: self.ids.mint_lease_id(),
            owner: LeaseOwner::Window { id: window },
            generation: LeaseGeneration::new(1),
        };
        let acquire = WorkspaceCommand::AcquireLease { workspace: chat.workspace.clone(), lease: lease.clone() };
        self.workspace.service.handle(acquire)?;
        // The window holds the lease: it goes back when the window closes.
        self.windows.hold_lease(chat.workspace.clone(), lease.clone());
        self.workspace_window(window)?.selected_terminal = Some(lease.lease_id);
        let Some(pty) = self.workspace.pty.clone() else { return Ok(()) };
        let (workspace, unstarted) = (chat.workspace.clone(), lease.clone());
        let put_back = move |core: &mut HostCore, _: &ReceiptTag| drop(core.release_terminal(&workspace, &unstarted));
        let (workspace, started) = (chat.workspace.clone(), lease.clone());
        let open = move || -> HostApply {
            let opened = pty.open(&started, &interactive_shell(Path::new(chat.directory.as_str()), TERMINAL_SIZE));
            Box::new(move |core, _, _| core.terminal_opened(&workspace, &started, opened))
        };
        let submitted = self.submit_lane_work_or(Some(window), LaneName::Folder, put_back, open);
        if submitted.is_err() {
            self.release_terminal(&chat.workspace, &lease).ok();
        }
        Ok(submitted?)
    }

    fn terminal_opened(
        &mut self,
        workspace: &WorkspaceId,
        lease: &ResourceLease,
        opened: Result<PtySessionHandle, PtyError>,
    ) -> Option<HostError> {
        let open = self.workspace.service.snapshot().open;
        let held = open.iter().any(|open| open.terminals.contains(lease));
        match (opened, held) {
            (Ok(_), true) => {
                self.workspace.running_terminals.insert(lease.lease_id);
                None
            }
            // The terminal or its window closed while the shell started: nobody else would end it.
            (Ok(session), false) => {
                self.workspace.pty.as_ref().map(|pty| pty.release(session, TERMINAL_GRACE));
                None
            }
            (Err(_), true) => {
                self.release_terminal(workspace, lease).ok();
                Some(NOT_DONE)
            }
            (Err(_), false) => None,
        }
    }

    /// Gives `lease` back, which ends what runs under it.
    fn release_terminal(&mut self, workspace: &WorkspaceId, lease: &ResourceLease) -> Result<(), HostError> {
        let outcome = self.workspace.service.handle(WorkspaceCommand::ReleaseLease {
            workspace: workspace.clone(),
            lease: lease.lease_id,
            generation: lease.generation,
        })?;
        self.forget_released(&outcome);
        // The lease is gone either way; what ran under it may not be.
        if outcome.release_failures.is_empty() { Ok(()) } else { Err(DomainError::ReleaseFailed.into()) }
    }

    /// The terminals `window` may use in `workspace`: its own and the workspace's, never another
    /// window's.
    fn terminals_of(&self, window: WindowId, workspace: &WorkspaceId) -> Vec<ResourceLease> {
        let usable = |lease: &ResourceLease| match &lease.owner {
            LeaseOwner::Window { id } => *id == window,
            LeaseOwner::Workspace { .. } => true,
            LeaseOwner::Application | LeaseOwner::Session { .. } => false,
        };
        let open = self.workspace.service.snapshot().open.into_iter().find(|open| open.id == *workspace);
        open.map(|open| open.terminals.into_iter().filter(usable).collect()).unwrap_or_default()
    }

    fn usable_terminal(&self, window: WindowId, lease: &ResourceLease) -> Result<WorkspaceId, HostError> {
        let workspace = self.chat_of(window)?.workspace;
        let usable = self.terminals_of(window, &workspace).contains(lease);
        if usable { Ok(workspace) } else { Err(DomainError::UnknownLease.into()) }
    }

    fn type_in_terminal(&mut self, window: WindowId, lease: &ResourceLease, input: &str) -> Result<(), HostError> {
        self.usable_terminal(window, lease)?;
        let pty = self.workspace.pty.clone().ok_or(NOT_DONE)?;
        pty.write(PtySessionHandle::from(lease), input.as_bytes()).map_err(|_| NOT_DONE)?;
        // An interrupt leaves the line that is being typed.
        if input.ends_with('\r')
            && let Some(state) = self.windows.get_mut(&window)
        {
            state.workspace_folder_input.clear();
        }
        Ok(())
    }

    /// Takes what the terminals wrote since the last frame and looks at the folder of every window
    /// that shows the workspace page for the first time. Returns whether a page changed.
    pub(super) fn poll_workspaces(&mut self) -> bool {
        for state in self.windows.values_mut() {
            state.workspace_on_screen = state.presented.as_ref().and_then(|presented| presented.workspace.clone());
        }
        for window in self.windows.ids() {
            let shown = self.windows.get(&window).filter(|state| state.summary.surface == Surface::Workspace);
            let Some(workspace) = shown.and_then(|state| state.chat.as_ref()).map(|chat| chat.workspace.clone()) else {
                continue;
            };
            if self.workspace.facts.contains_key(&workspace) {
                continue;
            }
            // Asked for once: a folder that cannot be read is not read again on every frame.
            self.workspace.facts.insert(workspace.clone(), WorkspaceFacts::default());
            if self.look_again(window) == Err(HostError::Busy(TaskSubmitError::QueueFull)) {
                self.workspace.facts.remove(&workspace);
            }
        }
        let Some(pty) = self.workspace.pty.clone().filter(|_| !self.workspace.running_terminals.is_empty()) else {
            return false;
        };
        let mut changed = false;
        for lease in self.workspace.service.snapshot().open.into_iter().flat_map(|open| open.terminals) {
            if !self.workspace.running_terminals.contains(&lease.lease_id) {
                continue;
            }
            match pty.take_output(PtySessionHandle::from(&lease)) {
                Ok(chunks) => {
                    for chunk in chunks {
                        changed |= self.workspace.service.terminal_wrote(lease.lease_id, &chunk.bytes);
                    }
                }
                // Its program ended; what it wrote stays until the terminal is closed.
                Err(_) => changed |= self.workspace.running_terminals.remove(&lease.lease_id),
            }
        }
        if changed {
            self.generation += 1;
        }
        changed
    }
}

/// The text part of a message `resource` names, as the timeline of a session has it or as it was
/// read for a run's report.
fn message_text<'a>(
    session: &'a codepuppy_session::Snapshot,
    reports: &'a [(PreviewResourceRef, String)],
    resource: &PreviewResourceRef,
) -> Option<&'a str> {
    if let Some((_, text)) = reports.iter().find(|(report, _)| report == resource) {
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

/// What the host's authority grants and, besides, the texts of the messages the host holds: the
/// report of an automation run is one. Its digest is taken from the very text that is then read.
struct MessageTexts<'a> {
    granted: &'a dyn codepuppy_preview::Ports,
    session: &'a codepuppy_session::Snapshot,
    reports: &'a [(PreviewResourceRef, String)],
}

impl codepuppy_preview::Ports for MessageTexts<'_> {
    fn authorise(
        &self,
        resource: &PreviewResourceRef,
        fence: &EpochFence,
    ) -> Result<codepuppy_preview::AuthorisedResource, codepuppy_preview::DomainError> {
        self.granted.authorise(resource, fence).or_else(|refused| {
            let text = message_text(self.session, self.reports, resource).ok_or(refused)?;
            Ok(codepuppy_preview::AuthorisedResource {
                fence: fence.clone(),
                location: None,
                plan: codepuppy_preview::ReadPlan::Bytes {
                    facts: codepuppy_preview::ContentFacts {
                        claimed_media_type: Some(String::from("text/markdown")),
                        ..Default::default()
                    },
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

/// Attaches `window` to the workspace of `directory` on the managed server. The folder is looked up
/// on the calling thread.
fn attach_window(
    service: &DesktopWorkspaces,
    directory: &CanonicalDirectory,
    window: WindowId,
) -> Result<(WorkspaceId, CanonicalDirectory), HostError> {
    attach_path(service, directory.as_str().to_owned(), window)
}

/// [`attach_window`] for a path as the user typed it, `~` for their home folder included.
fn attach_typed(
    service: &DesktopWorkspaces,
    typed: &str,
    window: WindowId,
) -> Result<(WorkspaceId, CanonicalDirectory), HostError> {
    let below_home = typed.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']));
    let home = below_home.and_then(|rest| {
        let home = codepuppy_platform::xdg_environment().ok()?.home;
        Some(home.join(rest.trim_start_matches(['/', '\\'])).to_string_lossy().into_owned())
    });
    let path = home.unwrap_or_else(|| typed.to_owned());
    if !Path::new(&path).is_absolute() {
        return Err(DomainError::Identity(IdentityError::Unresolvable(StorageFailure::NotAFile)).into());
    }
    attach_path(service, path, window)
}

fn attach_path(
    service: &DesktopWorkspaces,
    directory: String,
    window: WindowId,
) -> Result<(WorkspaceId, CanonicalDirectory), HostError> {
    let command = WorkspaceCommand::Attach { owner: ServerOwner::Managed, endpoint: None, directory, window };
    let outcome = service.handle(command)?;
    let attached = outcome.attached.ok_or(HostError::NoWorkspace)?;
    let open = outcome.snapshot.open.into_iter().find(|open| open.id == attached.workspace);
    open.map(|open| (open.id, open.directory)).ok_or(HostError::NoWorkspace)
}

impl Opening {
    /// The folder that has to be looked up before this can be opened.
    pub(super) fn folder(&self) -> Option<CanonicalDirectory> {
        match self {
            Self::Folder(directory) => Some(directory.clone()),
            Self::Link(DeepLinkRoute::OpenChat { directory, .. }) => {
                CanonicalDirectory::new(directory.as_deref()?).ok()
            }
            Self::Link(_) => None,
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
        core.preview(codepuppy_preview::Command::Open { window, resource })?;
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
        self.core.borrow().previews.service.pane(window)
    }

    /// The verified bytes with `digest` that some window's pane shows now, for the web view or converter
    /// that draws them; `None` as soon as no pane does.
    pub fn preview_document(&self, digest: &codepuppy_contracts::primitives::Sha256Digest) -> Option<Arc<[u8]>> {
        self.core.borrow().previews.service.document(digest)
    }

    /// Preview effects (reads to start or cancel, native views to show or hide) since the last take.
    pub fn take_preview_effects(&self) -> Vec<codepuppy_preview::Effect> {
        std::mem::take(&mut self.core.borrow_mut().previews.effects)
    }

    /// A press on the workspace page as `window` drew it. A page of a folder the window has left asks
    /// for nothing in the one it is in: only its tab is the window's own.
    pub fn workspace_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let pressed = self.core.borrow().pressed_page(window)?;
        let Some((page, stays)) = pressed else { return Ok(()) };
        match feature_workspace::intent_action(&page, intent) {
            Some(action) if stays || matches!(action, WorkspaceAction::SelectTab(_)) => {
                self.workspace_action(window, action)
            }
            _ => Ok(()),
        }
    }

    /// Forwards a workspace page action: tabs and selections stay in the window, a diff or file
    /// opens in the preview pane, terminals are leases of the workspace.
    pub fn workspace_action(&self, window: WindowId, action: WorkspaceAction) -> Result<(), HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let view = core.workspace_window(window)?;
        match action {
            WorkspaceAction::ChooseDirectory => core.choose_directory(window)?,
            WorkspaceAction::OpenDirectory { path } => core.open_directory(window, path)?,
            WorkspaceAction::CloseWorkspace => core.close_workspace(window)?,
            WorkspaceAction::SelectTab(tab) => {
                view.tab = tab;
                // The folder may have changed since it was listed; without one there is nothing to list.
                if core.chat_of(window).is_ok() {
                    core.look_again(window)?;
                }
            }
            WorkspaceAction::ToggleFolder { path, expand: false } => {
                view.expanded_folders.remove(&path);
            }
            WorkspaceAction::ToggleFolder { path, expand: true } => {
                view.expanded_folders.insert(path);
                core.look_again(window)?;
            }
            WorkspaceAction::LoadMoreFiles { folder } => core.load_more_files(window, folder)?,
            WorkspaceAction::OpenFile { path } => {
                view.selected_file = Some(path.clone());
                let workspace = core.chat_of(window)?.workspace;
                core.open_file(window, workspace, path)?;
            }
            WorkspaceAction::Change { path, action } => core.change_file(window, path, action)?,
            WorkspaceAction::SelectTerminal { lease } => view.selected_terminal = Some(lease),
            WorkspaceAction::NewTerminal => core.new_terminal(window)?,
            WorkspaceAction::CloseTerminal { lease } => {
                let workspace = core.usable_terminal(window, &lease)?;
                core.workspace_window(window)?.selected_terminal = None;
                core.release_terminal(&workspace, &lease)?;
            }
            WorkspaceAction::TypeInTerminal { lease, input } => core.type_in_terminal(window, &lease, &input)?,
            WorkspaceAction::PreviewBack => {
                core.preview(codepuppy_preview::Command::Back { window })?;
            }
            WorkspaceAction::PreviewForward => {
                core.preview(codepuppy_preview::Command::Forward { window })?;
            }
        }
        core.generation += 1;
        Ok(())
    }

    /// What the engine adapter reported about a workspace's files and changes.
    pub fn report_workspace(&self, workspace: WorkspaceId, facts: WorkspaceFacts) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.workspace.facts.insert(workspace, facts);
    }

    /// A PTY backend reported whether the terminal of `lease` runs. Until one does, a terminal
    /// shows as not running.
    pub fn report_terminal(&self, lease: LeaseId, running: bool) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        if running {
            core.workspace.running_terminals.insert(lease);
        } else {
            core.workspace.running_terminals.remove(&lease);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::ffi::OsString;
    use std::io::Read;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_platform::{ManagedChild, ProcessSpec, PtyOutputChunk, PtySessionSpec};
    use codepuppy_ui::host::{Mods, Runtime};
    use feature_workspace::{FOLDER_INPUT_KEY, IntegrityBadge, PreviewBodyView, PreviewPaneState};

    use super::*;

    /// Terminals that run nothing; `ends` is how each release goes and `left` what a shutdown leaves.
    struct Terminals {
        ends: Result<(), PtyError>,
        left: usize,
        released: Mutex<Vec<PtySessionHandle>>,
        /// Whether a program starts when one is opened.
        starts: AtomicBool,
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

    /// A host with a workspace and `terminals`, over a data root that these tests never write.
    fn host(ends: Result<(), PtyError>, left: usize) -> (DesktopHost, Arc<Terminals>) {
        let root = std::env::temp_dir().join("cp-terminals");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let terminals = Arc::new(Terminals { ends, left, released: Mutex::default(), starts: AtomicBool::new(false) });
        let mut environment = HostEnvironment::system(|_| None);
        environment.pty = Some(terminals.clone());
        let config = crate::bootstrap::launch_config(Some(Path::new("/tmp/cp-terminals-workspace"))).unwrap();
        (composition.desktop_host(config, environment), terminals)
    }

    /// A window with one new terminal.
    fn terminal(host: &DesktopHost) -> (WindowId, ResourceLease) {
        let window = host.open_window(Surface::Workspace).window();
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

    /// A host over the real file system, started in `folder` when there is one.
    fn real_host(folder: Option<&Folder>, adapt: impl FnOnce(&mut HostEnvironment)) -> DesktopHost {
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(data_root()).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let mut environment = HostEnvironment::system(|_| None);
        environment.workspace_fs = Some(Arc::new(codepuppy_platform::PlatformWorkspaceFs));
        adapt(&mut environment);
        let config = crate::bootstrap::launch_config(folder.map(|folder| folder.0.as_path())).unwrap();
        composition.desktop_host(config, environment)
    }

    /// Named by these tests and never written.
    fn data_root() -> PathBuf {
        std::env::temp_dir().join("cp-workspace-journeys")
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

    fn props(host: &DesktopHost, window: WindowId) -> feature_workspace::ViewProps {
        let core = host.core.borrow();
        core.workspace_page_props(window, core.windows.get(&window).unwrap())
    }

    /// Presses the row or button of the page's list `list` that stands at `index`.
    fn choose(rt: &mut Runtime<WindowShell>, window: WindowId, list: &'static str, index: usize) {
        rt.state.host().workspace_intent(window, UiIntent::Choose { listbox: list, index }).unwrap();
        draw(rt);
    }

    fn files(host: &DesktopHost, window: WindowId) -> Vec<String> {
        props(host, window).files.into_iter().map(|item| item.path).collect()
    }

    fn changes(host: &DesktopHost, window: WindowId) -> Vec<String> {
        props(host, window).changes.into_iter().map(|change| change.path).collect()
    }

    fn page_state(host: &DesktopHost, window: WindowId) -> PreviewPaneState {
        props(host, window).preview.state
    }

    fn shown_text(host: &DesktopHost, window: WindowId) -> Option<String> {
        match page_state(host, window) {
            PreviewPaneState::Ready { body: PreviewBodyView::Text { text }, .. } => Some(text),
            _ => None,
        }
    }

    #[test]
    fn a_window_without_a_folder_stays_without_one_until_a_real_folder_is_opened() {
        let host = real_host(None, |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 1800.0), Env::new(false, 2.0));
        draw(&mut rt);

        let unselected = |host: &DesktopHost| {
            assert_eq!((host.chat(window), props(host, window).directory), (None, None));
            assert!(host.workspaces_snapshot().open.is_empty());
        };
        unselected(&host);
        // Nothing typed names nothing, and neither does a path that is relative or not there.
        press(&mut rt, "workspace/choose");
        assert_eq!(host.job_error(window), Some(HostError::NoWorkspace));
        for wrong in ["not/absolute", "/nowhere/at/all"] {
            host.core.borrow_mut().windows.get_mut(&window).unwrap().workspace_folder_input.clear();
            type_text(&mut rt, wrong);
            press(&mut rt, "workspace/open-folder");
            assert!(matches!(host.job_error(window), Some(HostError::Workspace(DomainError::Identity(_)))));
            assert_eq!(props(&host, window).typed, wrong, "what was typed can be corrected");
            unselected(&host);
        }
        for action in [
            WorkspaceAction::NewTerminal,
            WorkspaceAction::CloseWorkspace,
            WorkspaceAction::ToggleFolder { path: String::from("src"), expand: true },
            WorkspaceAction::Change { path: String::from("a"), action: ChangeAction::Revert },
        ] {
            assert_eq!(host.workspace_action(window, action), Err(HostError::NoWorkspace));
        }
        unselected(&host);
        assert!(!data_root().exists(), "the data root is no folder of the user's");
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
        press(&mut rt, "workspace/choose");
        assert_eq!(host.chat(window).unwrap().directory, folder.directory());
        assert_eq!((host.job_error(window), props(&host, window).typed.as_str()), (None, ""));

        // The tree, down to a folder of the same name inside another (#1942).
        assert_eq!(files(&host, window), ["src", "README.md"]);
        choose(&mut rt, window, feature_workspace::FILES_KEY, 0);
        assert_eq!(files(&host, window), ["src", "src/src", "src/lib.rs", "README.md"]);
        choose(&mut rt, window, feature_workspace::FILES_KEY, 1);
        assert_eq!(files(&host, window), ["src", "src/src", "src/src/main.rs", "src/lib.rs", "README.md"]);
        choose(&mut rt, window, feature_workspace::FILES_KEY, 2);
        assert_eq!(shown_text(&host, window).as_deref(), Some("one\n"));
        choose(&mut rt, window, feature_workspace::FILES_KEY, 0);
        assert_eq!(files(&host, window), ["src", "README.md"], "a closed folder hides all below it");

        // Its changes: seen, staged and put back.
        folder.put("src/src/main.rs", "two\n");
        folder.put("src/lib.rs", "library\n");
        press(&mut rt, "workspace/tab-changes");
        assert_eq!(changes(&host, window), ["src/lib.rs", "src/src/main.rs"]);
        let button = |entry, part| codepuppy_ui::action_list_key(feature_workspace::CHANGES_KEY, entry, part);
        press(&mut rt, &button(1, "open"));
        let hunks = props(&host, window).hunks;
        let lines: Vec<&str> = hunks[0].lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(lines, ["one", "two"]);
        assert_eq!(shown_text(&host, window).as_deref(), Some("two\n"));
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
        press(&mut rt, "workspace/tab-changes");
        press(&mut rt, &button(0, "revert"));
        assert_eq!((host.job_error(window), folder.read("new.txt").as_str()), (Some(NOT_SAVED), "mine\n"));

        // A deleted file has a diff and no preview.
        folder.remove("README.md");
        press(&mut rt, "workspace/tab-changes");
        press(&mut rt, &button(0, "open"));
        assert_eq!(props(&host, window).hunks[0].lines[0].text, "# read me");
        assert_eq!(shown_text(&host, window).as_deref(), Some("one\n"));

        press(&mut rt, "workspace/close");
        let closed = props(&host, window);
        assert_eq!((host.chat(window), closed.directory, host.job_error(window)), (None, None, None));
        assert_eq!(closed.preview, feature_workspace::PreviewPaneView::default(), "no trace of the closed folder");
        assert!(host.workspaces_snapshot().open.is_empty() && host.core.borrow().workspace.facts.is_empty());
        let next = host.open_window(Surface::Workspace).window();
        assert_eq!(host.chat(next), None, "a folder closed everywhere is not opened again by itself");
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
            draw(&mut rt);
            press(&mut rt, "workspace/tab-changes");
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
        press_as_drawn(&mut one, &format!("{}#1", feature_workspace::FILE_OPTION_KEY));
        host.flush_background();
        assert_eq!(shown_text(&host, first).as_deref(), Some("b\n"));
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
        for key in [revert.as_str(), &stage, &change_button(0, "open"), "workspace/terminal-new", "workspace/close"] {
            go_to(&left);
            host.workspace_action(window, WorkspaceAction::SelectTab(WorkspaceTab::Changes)).unwrap();
            draw(&mut rt);
            go_to(&entered);
            assert_eq!(changes(&host, window), ["same.txt"], "the entered folder has a file of the same name");
            press_as_drawn(&mut rt, key);
            host.flush_background();
            assert_eq!([&left, &entered].map(|folder| folder.read("same.txt")), ["changed\n", "changed\n"], "{key}");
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
        press_as_drawn(&mut rt, "workspace/tab-files");
        assert_eq!(props(&host, window).tab, WorkspaceTab::Files);
        press(&mut rt, "workspace/tab-changes");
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
        host.core.borrow_mut().windows.get_mut(&window).unwrap().workspace_folder_input =
            folder.0.to_str().unwrap().to_owned();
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
            let rows = props(&host, window).files;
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
        let window = host.open_window(Surface::Workspace).window();
        let workspace = host.chat(window).unwrap().workspace;
        let limits = || {
            let TreeLimits { folders, rows } = host.core.borrow().tree_limits(&workspace);
            (folders.get("src").copied(), rows)
        };
        let listed = |rows: usize| {
            let row = |index| TreeRow {
                path: format!("src/{index}"),
                name: String::new(),
                depth: 1,
                kind: codepuppy_platform::filesystem::TreeRowKind::File,
            };
            let files = workspace_binding::tree_items((0..rows).map(row).collect());
            host.report_workspace(workspace.clone(), WorkspaceFacts { files, ..Default::default() });
            let more = WorkspaceAction::LoadMoreFiles { folder: String::from("src") };
            host.workspace_action(window, more).unwrap();
        };
        listed(FOLDER_ENTRIES);
        assert_eq!(limits(), (Some(2 * FOLDER_ENTRIES), TREE_ROWS), "the tree has room for the next batch");
        listed(TREE_ROWS);
        assert_eq!(limits(), (Some(3 * FOLDER_ENTRIES), 2 * TREE_ROWS));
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
        let ended = host.core.borrow_mut().folders.finish();
        host.core.borrow_mut().absorb_jobs(ended);
        assert_eq!(host.chat(window).unwrap().directory, second.directory());
        assert_eq!(page_state(&host, window), PreviewPaneState::NotAuthorised);
        assert_eq!(shown_text(&host, watching).as_deref(), Some("of the first folder"), "the other window stayed");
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

    /// Types `line` in the terminal `window` shows and polls until `answer` finds something in its text.
    /// The terminal shows the typed line too, so an answer has to be told from the question.
    fn answered<T>(host: &DesktopHost, window: WindowId, line: &str, answer: impl Fn(&str) -> Option<T>) -> T {
        host.core.borrow_mut().windows.get_mut(&window).unwrap().workspace_folder_input = line.to_owned();
        host.workspace_intent(window, UiIntent::Command(feature_workspace::SEND_TERMINAL_COMMAND)).unwrap();
        assert_eq!(props(host, window).typed, "", "the line went to the terminal");
        let deadline = Instant::now() + LONG;
        loop {
            host.poll_background();
            let text = props(host, window).terminal_output.unwrap_or_default();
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
        host.workspace_action(first, WorkspaceAction::SelectTab(WorkspaceTab::Changes)).unwrap();
        ask(&host, first, "echo same=$$.", &format!("same={one}."));

        // Another window's terminal can be neither closed nor typed into.
        let foreign = host.window_leases(second).remove(0);
        for action in [
            WorkspaceAction::CloseTerminal { lease: foreign.clone() },
            WorkspaceAction::TypeInTerminal { lease: foreign, input: String::from("exit\r") },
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

        // Going to another folder ends the terminals the window had in the one it left.
        let path = elsewhere.0.to_str().unwrap().to_owned();
        host.workspace_action(third, WorkspaceAction::OpenDirectory { path }).unwrap();
        host.flush_background();
        gone(three);
        assert!(props(&host, third).terminals.is_empty() && host.window_leases(third).is_empty());
        ask(&host, second, "echo still=$$.", &format!("still={two}."));

        // A program that ends by itself leaves its text and a terminal that takes nothing more.
        ask(&host, second, "echo last=$((0+1)).; exit", "last=1.");
        let deadline = Instant::now() + LONG;
        while props(&host, second).terminals[0].running {
            assert!(Instant::now() < deadline);
            host.poll_background();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(props(&host, second).terminal_output.unwrap().contains("last=1."));
        host.workspace_intent(second, UiIntent::Command(feature_workspace::NEW_TERMINAL_COMMAND)).unwrap();
        host.flush_background();
        let again = process_of(&host, second);

        host.close_window(second);
        host.close_window(third);
        gone(again);
        assert_eq!(host.shutdown(LONG).owned_children_remaining, 0);
        assert!([one, two, three, again].into_iter().all(|process| !runs(process)));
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
        };
        host.core.borrow_mut().history_arrived(SessionId::new("ses_run").unwrap(), history).unwrap();
        host.open_preview(window, block("msg_report:text:0")).unwrap();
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
        let real = ["python-docx.docx", "openpyxl.xlsx", "python-pptx.pptx", "quartz.pdf", "pillow.png"];
        for name in real {
            run_tool("/bin/cp", &[&sample(name), "."], &folder.0);
        }
        let host = real_host(Some(&folder), |_| {});
        let shell = host.open_window(Surface::Workspace);
        let window = shell.window();
        let mut rt = shell.headless((1280.0, 2400.0), Env::new(false, 2.0));
        draw(&mut rt);
        let expected = [
            ("python-docx.docx", "workspace/preview-pages", "First bold & plain text\twith a tab"),
            ("openpyxl.xlsx", "workspace/preview-pages", "1 · 预算\nItem\tCost\n电脑 <1>\t1299.5\t\tTRUE"),
            ("python-pptx.pptx", "workspace/preview-pages", "2 · Agenda\nFirst point"),
            ("quartz.pdf", "workspace/preview-pages", "第二行 with 中文"),
            ("pillow.png", "workspace/preview-image", "image/png · 48 × 32 · "),
            ("drawing.svg", "workspace/preview-image", "image/svg+xml · 30 × 20 · "),
            ("drawing.svg", "workspace/preview-image-words", "架构图"),
        ];
        for (name, key, says) in expected {
            let index = files(&host, window).iter().position(|path| path == name).unwrap();
            choose(&mut rt, window, feature_workspace::FILES_KEY, index);
            let state = page_state(&host, window);
            assert!(matches!(state, PreviewPaneState::Ready { .. }), "{name}: {state:?}");
            // It is drawn, and what is drawn says it.
            assert!(rt.find(feature_workspace::PREVIEW_SURFACE_KEY).is_some() && rt.find(key).is_some(), "{name}");
            let nodes = rt.accessibility_tree().nodes;
            let drawn = nodes.iter().find(|(_, node)| node.author_id() == Some(key)).unwrap().1.value().unwrap();
            assert!(drawn.contains(says), "{name}: {drawn}");
            // The view that draws the pages or the pixels still gets the verified bytes themselves.
            let current = host.preview_pane(window).unwrap().status;
            let codepuppy_preview::PreviewStatus::Ready(ready) = current else { panic!("{name}") };
            let (digest, length) = ready.content.map(|content| (content.digest, content.byte_len)).unwrap();
            let bytes = host.preview_document(&digest).unwrap();
            assert_eq!((codepuppy_platform::crypto::sha256(&bytes), bytes.len() as u64), (digest, length), "{name}");
        }
        assert_eq!(host.job_error(window), None);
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
        let PreviewPaneState::Ready { body: PreviewBodyView::Document { pages, more: false }, .. } = &state else {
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
        assert_eq!(page_state(&host, window), PreviewPaneState::Failed);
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
        assert!(host.core.borrow().workspace.running_terminals.is_empty());
    }

    #[test]
    fn a_terminal_that_cannot_start_gives_its_lease_back_and_says_so() {
        let (host, _terminals) = host(Ok(()), 0);
        let (window, _) = terminal(&host);
        host.flush_background();
        assert!(host.window_leases(window).is_empty() && props(&host, window).terminals.is_empty());
        assert_eq!(host.job_error(window), Some(NOT_DONE));
    }
}
