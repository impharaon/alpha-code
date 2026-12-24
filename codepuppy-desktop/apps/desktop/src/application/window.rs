//! Window use cases: opening and closing windows, switching pages and running closed commands.

use super::*;

impl HostCore {
    /// Switches `window` to `surface`; a native preview view follows its mode.
    pub(super) fn switch_surface(&mut self, window: WindowId, surface: Surface) {
        let Some(state) = self.windows.get_mut(&window) else { return };
        let before = state.summary.surface;
        state.summary.surface = surface;
        if surface == Surface::Conversation && before != surface {
            // Coming back to the conversation shows the requests that still wait.
            state.collapsed_approvals.clear();
        }
        self.kernel.generation += 1;
        if before.mode() != surface.mode() {
            // A native preview view belongs to its mode: leaving the mode hides it, returning shows it.
            self.preview(codepuppy_preview::Command::SetMode { window, mode: surface.mode(), focus: None }).ok();
        }
    }
}

impl DesktopHost {
    /// Opens a window on `surface` in the host's locale and the look of the settings.
    pub fn open_window(&self, surface: Surface) -> WindowShell {
        let locale = self.core.borrow().kernel.locale;
        self.open_window_with(surface, locale, None)
    }

    /// Opens a window that is switched to `theme` for now, if to any.
    pub fn open_window_with(&self, surface: Surface, locale: Locale, theme: Option<ThemeChoice>) -> WindowShell {
        // A new window composes in the workspace named on the command line or chosen last; without one
        // it starts with no chat (a chat link can still open one in it) and a chat action says that no
        // workspace is open. The data root is never a workspace.
        let folder = self.core.borrow().workspace.default_directory.clone();
        self.add_window(surface, locale, theme, folder)
    }

    /// Opens a window that composes in `folder`, whatever the others are in.
    pub fn open_window_in(&self, folder: CanonicalDirectory) -> WindowShell {
        let locale = self.core.borrow().kernel.locale;
        self.add_window(Surface::Models, locale, None, Some(folder))
    }

    fn add_window(
        &self,
        surface: Surface,
        locale: Locale,
        theme: Option<ThemeChoice>,
        folder: Option<CanonicalDirectory>,
    ) -> WindowShell {
        let mut core = self.core.borrow_mut();
        let window = core.kernel.ids.mint_window_id();
        let summary = WindowSummary { surface, theme, locale, picker_open: false };
        // A staged start looks the folder up once the window drew its first frame.
        let (now, later) = match folder {
            Some(chosen) if core.start.is_staged() => (None, Some(chosen)),
            chosen => (chosen, None),
        };
        let chat = now
            .and_then(|directory| core.attach(&directory, window).ok())
            .map(|(workspace, directory)| ChatSlot { workspace, directory, session: None });
        let mut state = WindowState::new(summary, chat);
        state.opening.extend(later.map(Opening::Folder));
        core.windows.insert(window, state);
        core.kernel.generation += 1;
        core.observe_memory(Some(window));
        let workspace =
            core.windows.get(&window).and_then(|state| state.chat.as_ref()).map(|chat| chat.workspace.clone());
        // A window's preview pane follows the workspace its chat is in; reads it was not authorised
        // for are refused by the preview domain itself.
        core.preview(codepuppy_preview::Command::WorkspaceChanged { window, workspace }).ok();
        core.preview(codepuppy_preview::Command::SetMode { window, mode: surface.mode(), focus: None }).ok();
        WindowShell::new(self.clone(), window)
    }

    /// Closes `window`: the workspace domain takes back the leases it held (and no other
    /// window's) as it detaches, and every draft it composed is discarded.
    pub fn close_window(&self, window: WindowId) {
        let mut core = self.core.borrow_mut();
        core.windows.remove(window);
        core.links.window_gone(window);
        core.give_up_unconfirmed(window);
        // The window's native view and reads go with it.
        core.preview(codepuppy_preview::Command::CloseWindow { window }).ok();
        core.leave_workspaces(window);
        let keys: Vec<DraftKey> =
            core.conversation.session.snapshot().drafts.keys().filter(|key| key.window == window).cloned().collect();
        for key in keys {
            // Discarding a draft cannot fail.
            core.conversation.session.apply(codepuppy_session::Command::DiscardDraft { key }).ok();
        }
        core.kernel.generation += 1;
    }

    /// The chat `window` composes in.
    pub fn chat(&self, window: WindowId) -> Option<ChatSlot> {
        self.core.borrow().windows.get(&window).and_then(|state| state.chat.clone())
    }

    /// The leases `window` holds now (its terminals); they go back when it closes.
    pub fn window_leases(&self, window: WindowId) -> Vec<ResourceLease> {
        self.core.borrow().windows.leases_of(window).into_iter().map(|held| held.lease).collect()
    }

    /// Every open window, the oldest first.
    pub fn open_windows(&self) -> Vec<WindowShell> {
        self.core.borrow().windows.ids().into_iter().map(|window| WindowShell::new(self.clone(), window)).collect()
    }

    /// The user's own shortcuts, by command id.
    pub(crate) fn keybinds(&self) -> BTreeMap<String, String> {
        let settings = self.core.borrow().settings.shared_snapshot();
        settings.ui.as_ref().map(|ui| ui.value.keybinds.clone()).unwrap_or_default()
    }

    pub fn window(&self, window: WindowId) -> Option<WindowSummary> {
        self.core.borrow().windows.get(&window).map(|state| state.summary)
    }

    /// What `window` showed in its last frame.
    pub fn presented(&self, window: WindowId) -> Option<Presented> {
        self.core.borrow().windows.get(&window).and_then(|state| state.presented.clone())
    }

    /// Whether `window` has not yet shown the current state of the services.
    pub fn is_stale(&self, window: WindowId) -> bool {
        let core = self.core.borrow();
        let Some(state) = core.windows.get(&window) else { return false };
        let published = core.settings.shared_snapshot();
        let shown = state.presented.as_ref().map(|presented| &presented.settings);
        state.rendered_generation != core.kernel.generation || shown != Some(&published.ui)
    }

    /// Selects the surface whose navigation tab is `key`.
    pub fn select_tab(&self, window: WindowId, key: &str) {
        if let Some(surface) = Surface::from_tab_key(key) {
            self.set_surface(window, surface);
        }
    }

    pub fn set_surface(&self, window: WindowId, surface: Surface) {
        self.core.borrow_mut().switch_surface(window, surface);
    }

    /// Runs a closed command in `window`: the command table names the page or action it addresses.
    pub fn run_command(&self, window: WindowId, command: Command) -> Result<(), HostError> {
        match command_route(command) {
            CommandRoute::Navigate(surface) => self.set_surface(window, surface),
            CommandRoute::Conversation(action) => return self.conversation_action(window, action),
            CommandRoute::Models(action) => return self.models_action(window, action),
            CommandRoute::Picker(action) => return self.picker_action(window, action),
            CommandRoute::Settings(action) => self.settings_action(window, action)?,
            CommandRoute::Workspace(action) => return self.workspace_action(window, action),
            CommandRoute::Customization(action) => return self.customization_action(window, action),
            CommandRoute::RunSelectedAutomation => {
                let selected = {
                    let core = self.core.borrow();
                    let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
                    core.automation_props(state).selected
                };
                let id =
                    selected.ok_or(AutomationError::Domain(codepuppy_automation::DomainError::UnknownAutomation))?;
                return self.automation_action(window, AutomationAction::RunNow(id));
            }
            CommandRoute::ToggleTheme => {
                let mut core = self.core.borrow_mut();
                let saved = core.settings.shared_snapshot().ui.as_ref().map(|ui| ui.value.appearance.color_scheme);
                let state = core.windows.get_mut(&window).ok_or(HostError::UnknownWindow)?;
                state.switch_scheme(saved);
                core.kernel.generation += 1;
            }
            CommandRoute::SignIn => {
                let edition = self.core.borrow().account.host.as_ref().map(|account| account.edition);
                let edition = edition.ok_or(HostError::AccountUnavailable)?;
                return self.account_action(window, AccountAction::SignIn(edition));
            }
            CommandRoute::SignOut => {
                // The window signs out the account it showed; a window still showing an earlier
                // account signs out nothing.
                let epoch = {
                    let core = self.core.borrow();
                    if core.account.host.is_none() {
                        return Err(HostError::AccountUnavailable);
                    }
                    core.shown_epoch(window)
                };
                return self.account_action(window, AccountAction::SignOut { epoch });
            }
            CommandRoute::CollapseApproval => return self.core.borrow_mut().collapse_approval(window),
            CommandRoute::NewWindow => {
                let WindowSummary { locale, theme, .. } = self.window(window).ok_or(HostError::UnknownWindow)?;
                let opened = self.open_window_with(Surface::Models, locale, theme).window();
                let mut core = self.core.borrow_mut();
                let unsaved_scheme = core.windows.get(&window).and_then(|state| state.unsaved_scheme);
                if let Some(state) = core.windows.get_mut(&opened) {
                    state.unsaved_scheme = unsaved_scheme;
                }
            }
        }
        Ok(())
    }

    /// The settings section `window` shows.
    pub fn settings_section(&self, window: WindowId) -> Option<SettingsSectionTab> {
        self.core.borrow().windows.get(&window).map(|state| state.section)
    }

    /// The Customization Center channel `window` shows, with the entry selected in it.
    pub fn customization_choice(
        &self,
        window: WindowId,
    ) -> Option<(feature_customization::CustomizationChannel, Option<feature_customization::ItemRef>)> {
        let core = self.core.borrow();
        let state = core.windows.get(&window)?;
        Some((state.customization.channel, state.customization.selected.clone()))
    }

    /// The automation selected on `window`'s automations page.
    pub fn selected_automation(&self, window: WindowId) -> Option<codepuppy_contracts::entities::AutomationId> {
        self.core.borrow().windows.get(&window).and_then(|state| state.automation.clone())
    }
}
