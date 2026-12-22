//! Workspace use cases: chats attach to workspaces, the workspace page, terminals and previews.

use super::*;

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
            self.forget_released(&outcome.released);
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
    /// authorised workspace file is read through the preview reader, on the background worker; every
    /// other effect is left for its adapter.
    pub(super) fn preview(
        &mut self,
        command: codepuppy_preview::Command,
    ) -> Result<codepuppy_preview::Outcome, HostError> {
        let outcome = self.previews.service.apply(command, self.previews.authority.as_ref())?;
        let mut refused = Vec::new();
        for effect in &outcome.effects {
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
                        refused.push((window, request));
                    }
                }
                (other, _) => self.previews.effects.push(other.clone()),
            }
        }
        for (window, request) in refused {
            let failed = codepuppy_preview::Command::FetchFailed { window, request };
            if let Ok(failed) = self.previews.service.apply(failed, self.previews.authority.as_ref()) {
                self.previews.effects.extend(failed.effects);
            }
        }
        self.generation += 1;
        Ok(outcome)
    }

    pub(super) fn workspace_page_props(&self, window: WindowId, state: &WindowState) -> feature_workspace::ViewProps {
        let chat = state.chat.as_ref();
        let directory = chat.map(|chat| &chat.directory).or(self.workspace.default_directory.as_ref());
        let workspace = chat.map(|chat| &chat.workspace);
        let facts = workspace.and_then(|workspace| self.workspace.facts.get(workspace));
        let snapshot = self.workspace.service.snapshot();
        let terminals: Vec<ResourceLease> = snapshot
            .open
            .iter()
            .find(|open| Some(&open.id) == workspace)
            .map(|open| open.terminals.clone())
            .unwrap_or_default();
        let pane = self.previews.service.pane(window);
        let sources = WorkspaceSources { facts, terminals: &terminals, running: &self.workspace.running_terminals };
        workspace_binding::page_props(directory, &state.workspace_view, sources, pane.as_ref())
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
                self.forget_released(&outcome.released);
            }
            self.sync_roots();
        }
        if let Some(state) = self.windows.get_mut(&window) {
            state.chat = Some(ChatSlot { workspace: workspace.clone(), directory, session });
        }
        if moved {
            // What the pane shows is authorised again in the workspace the window is in now; a file
            // of the one it left is blocked by the preview domain itself.
            let changed = codepuppy_preview::Command::WorkspaceChanged { window, workspace: Some(workspace) };
            self.preview(changed).ok();
        }
    }

    /// Leases a workspace released (it closed with its last window) belong to no window any more.
    pub(super) fn forget_released(&mut self, released: &[ResourceLease]) {
        for lease in released {
            self.windows.lease_released(lease);
        }
    }
}

/// Attaches `window` to the workspace of `directory` on the managed server. The folder is looked up
/// on the calling thread.
fn attach_window(
    service: &DesktopWorkspaces,
    directory: &CanonicalDirectory,
    window: WindowId,
) -> Result<(WorkspaceId, CanonicalDirectory), HostError> {
    let command = WorkspaceCommand::Attach {
        owner: ServerOwner::Managed,
        endpoint: None,
        directory: directory.as_str().to_owned(),
        window,
    };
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

    /// Preview effects (reads to start or cancel, native views to show or hide) since the last take.
    pub fn take_preview_effects(&self) -> Vec<codepuppy_preview::Effect> {
        std::mem::take(&mut self.core.borrow_mut().previews.effects)
    }

    /// A press on the workspace page.
    pub fn workspace_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            feature_workspace::intent_action(&core.workspace_page_props(window, state), intent)
        };
        match action {
            Some(action) => self.workspace_action(window, action),
            None => Ok(()),
        }
    }

    /// Forwards a workspace page action: tabs and selections stay in the window, a diff or file
    /// opens in the preview pane, terminals are leases of the workspace.
    pub fn workspace_action(&self, window: WindowId, action: WorkspaceAction) -> Result<(), HostError> {
        let resource = {
            let mut guard = self.core.borrow_mut();
            let core = &mut *guard;
            let workspace = core
                .windows
                .get(&window)
                .ok_or(HostError::UnknownWindow)?
                .chat
                .as_ref()
                .map(|chat| chat.workspace.clone());
            core.generation += 1;
            let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
            match action {
                WorkspaceAction::SelectTab(tab) => {
                    state.workspace_view.tab = tab;
                    return Ok(());
                }
                WorkspaceAction::OpenFile { path } => {
                    state.workspace_view.selected_file = Some(path.clone());
                    path
                }
                WorkspaceAction::Change { path, action } => {
                    state.workspace_view.selected_change = Some(path.clone());
                    if action != feature_workspace::ChangeAction::Open {
                        // Staging and reverting go through the engine's file tools, not connected yet.
                        return Err(HostError::NotConnected(Command::WorkspaceChoose));
                    }
                    path
                }
                WorkspaceAction::SelectTerminal { lease } => {
                    state.workspace_view.selected_terminal = Some(lease);
                    return Ok(());
                }
                WorkspaceAction::NewTerminal => {
                    let workspace = workspace.ok_or(HostError::NoWorkspace)?;
                    let lease = ResourceLease {
                        lease_id: core.ids.mint_lease_id(),
                        owner: LeaseOwner::Window { id: window },
                        generation: LeaseGeneration::new(1),
                    };
                    let lease_id = lease.lease_id;
                    let acquire = codepuppy_workspace::Command::AcquireLease {
                        workspace: workspace.clone(),
                        lease: lease.clone(),
                    };
                    core.workspace.service.handle(acquire)?;
                    // The window holds the lease: it goes back when the window closes.
                    core.windows.hold_lease(workspace, lease);
                    if let Some(state) = core.windows.get_mut(&window) {
                        state.workspace_view.selected_terminal = Some(lease_id);
                    }
                    return Ok(());
                }
                WorkspaceAction::CloseTerminal { lease } => {
                    let workspace = workspace.ok_or(HostError::NoWorkspace)?;
                    core.workspace.service.handle(codepuppy_workspace::Command::ReleaseLease {
                        workspace,
                        lease: lease.lease_id,
                        generation: lease.generation,
                    })?;
                    core.windows.lease_released(&lease);
                    if let Some(state) = core.windows.get_mut(&window) {
                        state.workspace_view.selected_terminal = None;
                    }
                    return Ok(());
                }
                WorkspaceAction::PreviewBack => {
                    core.preview(codepuppy_preview::Command::Back { window })?;
                    return Ok(());
                }
                WorkspaceAction::PreviewForward => {
                    core.preview(codepuppy_preview::Command::Forward { window })?;
                    return Ok(());
                }
                // Listing a folder needs a directory-listing adapter, which no adapter crate offers yet.
                WorkspaceAction::ChooseDirectory
                | WorkspaceAction::CloseWorkspace
                | WorkspaceAction::ToggleFolder { .. } => {
                    return Err(HostError::NotConnected(Command::WorkspaceChoose));
                }
            }
        };
        let workspace = self.chat(window).map(|chat| chat.workspace).ok_or(HostError::NoWorkspace)?;
        self.open_preview(
            window,
            PreviewResourceRef::WorkspaceFile { workspace_id: workspace, relative_path: resource },
        )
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
