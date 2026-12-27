//! Window use cases: opening and closing windows, switching pages and running closed commands.

use codepuppy_ui::FrameIntent;
use codepuppy_workspace::LayoutChange;

use super::shell::arrange_columns;
use super::*;
use crate::navigation::FIRST_PAGE;
use crate::shell::SystemAsk;

impl HostCore {
    /// Switches `window` to `surface`; a native preview view follows its mode. The workspace opens beside
    /// the chat, which the window goes to for it.
    pub(super) fn switch_surface(&mut self, window: WindowId, surface: Surface) {
        self.keep_way_back(window, surface);
        let Some(state) = self.windows.get_mut(&window) else { return };
        let before = state.summary.surface;
        let surface = if surface == Surface::Workspace {
            state.columns.show(Column::Rail, true, true);
            Surface::Conversation
        } else {
            surface
        };
        state.summary.surface = surface;
        // What is open over the composer closes with the chat.
        state.summary.composer_picker_open &= surface == Surface::Conversation;
        if before == Surface::Models {
            self.providers_left(window);
        }
        if surface == Surface::Conversation && before != surface {
            // Coming back to the conversation shows the requests that still wait.
            self.own::<ApprovalHost>().unfold(window);
            self.observe_home(window);
        }
        if surface == Surface::Account && before != surface {
            self.account_page_opened();
        }
        if surface == Surface::Settings && before != surface {
            self.settings_page_opened(window);
        }
        self.windows.redraw(window);
        if before.mode() != surface.mode() {
            // A native preview view belongs to its mode: leaving the mode hides it, returning shows it.
            self.preview(codepuppy_preview::Command::SetMode { window, mode: surface.mode(), focus: None }).ok();
        }
    }

    /// Switches `window` to the page that an entry of the sidebar or a link names `surface`. Of the models that is
    /// the page of the settings; the one with the picker has a command of its own.
    pub(super) fn enter_page(&mut self, window: WindowId, surface: Surface) {
        match surface {
            Surface::Models => self.show_providers(window),
            surface => self.switch_surface(window, surface),
        }
    }
}

impl HostCore {
    /// The user dragged the edge of `column` to `width`.
    fn resize_column(&mut self, window: WindowId, column: Column, width: f32) {
        let Some(state) = self.windows.get_mut(&window) else { return };
        if !state.columns.resize(column, width) {
            return;
        }
        let width = state.columns.width(column, true);
        self.windows.redraw(window);
        if column == Column::Sidebar {
            // Wider than the type holds is none a screen has.
            self.arrange(LayoutChange::ResizeSidebar(width.clamp(0.0, f32::from(u16::MAX)) as u16));
        }
    }

    /// Closes the notice that `window` showed as it was asked to, of the chat it was in then. What waits below
    /// it was not read and is shown next, and what came since stays. Whether there was one.
    fn close_notice(&mut self, window: WindowId) -> bool {
        let Some(state) = self.windows.get(&window) else { return false };
        let picture = state.pressed(|drawn| Some(drawn));
        let Some(shown) = picture.and_then(|drawn| drawn.places.get(&Place::Notices)) else {
            return false;
        };
        let catalog = codepuppy_ui::I18nCatalog::new(state.summary.locale);
        let is_shown = |failure: HostError| status_binding::view(&failure, &catalog) == *shown;
        // The key of the model may have come or gone since it was drawn.
        let is_said = |why: &Unsent| [false, true].into_iter().filter_map(|misses| why.notice(misses)).any(is_shown);
        let chat = picture.and_then(|drawn| drawn.draft.clone());
        if state.job_error.clone().is_some_and(is_shown) {
            if let Some(state) = self.windows.get_mut(&window) {
                state.job_error = None;
            }
        } else if let Some(chat) = chat
            && self.conversation.unsent(&chat).is_some_and(is_said)
        {
            self.conversation.unsent_read(&chat);
        }
        self.windows.redraw(window);
        true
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
        // A new window composes in the workspace named on the command line; without one it begins in the
        // default folder once it is polled (`begin_in_a_folder`). The data root is never a workspace.
        let folder = self.core.borrow().workspace.first_folder();
        self.add_window(surface, locale, theme, folder)
    }

    /// Opens a window that composes in `folder`, whatever the others are in.
    pub fn open_window_in(&self, folder: CanonicalDirectory) -> WindowShell {
        let locale = self.core.borrow().kernel.locale;
        self.add_window(FIRST_PAGE, locale, None, Some((folder, true)))
    }

    /// Opens a window in `folder`, and whether the user named that.
    fn add_window(
        &self,
        surface: Surface,
        locale: Locale,
        theme: Option<ThemeChoice>,
        folder: Option<(CanonicalDirectory, bool)>,
    ) -> WindowShell {
        let mut core = self.core.borrow_mut();
        let window = core.kernel.ids.mint_window_id();
        let summary = WindowSummary {
            surface: Surface::Conversation,
            theme,
            locale,
            picker_open: false,
            composer_picker_open: false,
        };
        // A staged start looks the folder up once the window drew its first frame.
        let (now, later) = match folder {
            Some(chosen) if core.start.is_staged() => (None, Some(chosen)),
            chosen => (chosen, None),
        };
        let chat = now
            .and_then(|(directory, by_user)| core.attach(&directory, window, by_user).ok())
            .map(|(workspace, directory)| ChatSlot { workspace, directory, session: None });
        let mut state = WindowState::new(summary, chat);
        state.opening.extend(later.map(|(directory, by_user)| Opening::Folder { directory, by_user }));
        arrange_columns(core.shell.layout(), &mut state.columns);
        core.windows.insert(window, state);
        core.show_unsent(window);
        core.kernel.redraw();
        core.observe_memory(Some(window));
        let workspace =
            core.windows.get(&window).and_then(|state| state.chat.as_ref()).map(|chat| chat.workspace.clone());
        // A window's preview pane follows the workspace its chat is in; reads it was not authorised
        // for are refused by the preview domain itself.
        core.preview(codepuppy_preview::Command::WorkspaceChanged { window, workspace }).ok();
        core.preview(codepuppy_preview::Command::SetMode { window, mode: SurfaceMode::Chat, focus: None }).ok();
        core.switch_surface(window, surface);
        WindowShell::new(self.clone(), window)
    }

    /// Closes `window`: the workspace domain takes back the leases it held (and no other
    /// window's) as it detaches and keeps the files it did not save, and every draft it composed is discarded.
    pub fn close_window(&self, window: WindowId) {
        let mut core = self.core.borrow_mut();
        core.end_typing(window);
        core.windows.remove(window);
        core.links.window_gone(window);
        core.kernel.window_gone(window);
        core.give_up_unconfirmed(window);
        // The window's native view and reads go with it.
        core.preview(codepuppy_preview::Command::CloseWindow { window }).ok();
        core.leave_workspaces(window);
        core.conversation.discard_drafts(window);
        core.kernel.redraw();
    }

    /// The chat `window` composes in.
    pub fn chat(&self, window: WindowId) -> Option<ChatSlot> {
        self.core.borrow().windows.get(&window).and_then(|state| state.chat.clone())
    }

    /// The leases `window` holds now (its terminals); they go back when it closes.
    pub fn window_leases(&self, window: WindowId) -> Vec<ResourceLease> {
        self.core.borrow().leases_of(window)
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
        self.core.borrow().windows.get(&window).and_then(|state| state.presented.as_deref().cloned())
    }

    /// Whether `window` has not yet shown the current state of the services, or of what is its own. Another
    /// window that looks different, scrolls or is typed in is none of that.
    pub fn is_stale(&self, window: WindowId) -> bool {
        let core = self.core.borrow();
        let Some(state) = core.windows.get(&window) else { return false };
        let published = core.settings.shared_snapshot();
        let shown = state.presented.as_ref().map(|presented| (&presented.settings, presented.document));
        let now = core.kernel.clock.now_utc();
        let is_late = state.presented.as_ref().is_some_and(|presented| presented.sidebar.is_late(now));
        let is_new = state.is_changed || state.rendered_generation != core.kernel.generation;
        is_late || is_new || shown != Some((&published.ui, published.state))
    }

    #[cfg(test)]
    pub(crate) fn stale_facts(&self, window: WindowId) -> String {
        let core = self.core.borrow();
        let Some(state) = core.windows.get(&window) else { return String::from("window_closed") };
        let published = core.settings.shared_snapshot();
        let shown = state.presented.as_ref().map(|presented| (&presented.settings, presented.document));
        let now = core.kernel.clock.now_utc();
        let sidebar_late = state.presented.as_ref().is_some_and(|presented| presented.sidebar.is_late(now));
        let settings_differ = shown != Some((&published.ui, published.state));
        let generation_older = state.rendered_generation != core.kernel.generation;
        let redraws = super::kernel::redraw_trace::format_since(state.rendered_generation);
        format!(
            "is_changed={}, generation_older={} ({}->{}), settings_differ={}, sidebar_late={}, redraws={redraws}",
            state.is_changed,
            generation_older,
            state.rendered_generation,
            core.kernel.generation,
            settings_differ,
            sidebar_late,
        )
    }

    /// Takes a press on the frame of `window` itself: a mode, the toggle of the rail or the edge of a column.
    pub(crate) fn frame_intent(&self, window: WindowId, intent: FrameIntent) {
        match intent {
            FrameIntent::Pressed(key) => match Surface::from_tab_key(key) {
                Some(Surface::Workspace) => self.toggle_column(window, Column::Rail),
                Some(surface) => self.set_surface(window, surface),
                None => {}
            },
            FrameIntent::Resized(column, width) => self.core.borrow_mut().resize_column(window, column, width),
            FrameIntent::NoticeClosed => {
                self.close_notice(window);
            }
        }
    }

    /// Closes the notice `window` shows. Whether there was one.
    pub(crate) fn close_notice(&self, window: WindowId) -> bool {
        self.core.borrow_mut().close_notice(window)
    }

    /// Opens or closes `column` of `window`.
    pub(crate) fn show_column(&self, window: WindowId, column: Column, shown: bool) {
        let mut core = self.core.borrow_mut();
        if let Some(state) = core.windows.get_mut(&window) {
            let in_chat = state.is_in_chat();
            state.columns.show(column, shown, in_chat);
            core.windows.redraw(window);
            if column == Column::Sidebar {
                core.arrange(LayoutChange::CloseSidebar(!shown));
            }
        }
    }

    /// Closes `column` of `window` if it is shown, and opens it if not. The rail stands beside the chat
    /// alone; on another page there is none to open or close.
    fn toggle_column(&self, window: WindowId, column: Column) {
        let shown = self.core.borrow().windows.get(&window).and_then(|state| {
            let in_chat = state.is_in_chat();
            (in_chat || column == Column::Sidebar).then(|| state.columns.shows(column, in_chat))
        });
        if let Some(shown) = shown {
            self.show_column(window, column, !shown);
        }
    }

    /// Whether `window` shows the page `surface` now.
    pub fn shows(&self, window: WindowId, surface: Surface) -> bool {
        self.core.borrow().windows.get(&window).is_some_and(|state| state.shows(surface))
    }

    pub fn set_surface(&self, window: WindowId, surface: Surface) {
        self.core.borrow_mut().switch_surface(window, surface);
    }

    /// Runs a closed command in `window`: the command table names the page or action it addresses.
    pub fn run_command(&self, window: WindowId, command: Command) -> Result<(), HostError> {
        match command_route(command) {
            CommandRoute::Navigate(surface) => self.set_surface(window, surface),
            CommandRoute::ToggleColumn(column) => self.toggle_column(window, column),
            CommandRoute::Search => return self.core.borrow_mut().open_palette(window),
            CommandRoute::Conversation(action) => return self.conversation_action(window, action),
            CommandRoute::Models(action) => return self.models_action(window, action),
            CommandRoute::Picker(action) => return self.picker_action(window, action),
            CommandRoute::AddEndpoint => return self.add_endpoint(window),
            CommandRoute::Settings(action) => self.settings_action(window, action)?,
            CommandRoute::Workspace(action) => return self.workspace_action(window, action),
            CommandRoute::Customization(action) => return self.customization_action(window, action),
            CommandRoute::RunSelectedAutomation => {
                let selected = self.core.borrow().shown_automation(window);
                let id =
                    selected.ok_or(AutomationError::Domain(codepuppy_automation::DomainError::UnknownAutomation))?;
                return self.automation_action(window, AutomationAction::RunNow(id));
            }
            CommandRoute::ToggleTheme => {
                self.core.borrow_mut().own::<SettingsScope>().switch_scheme(window)?;
            }
            CommandRoute::SignIn => {
                let edition = self.core.borrow().account.edition();
                let edition = edition.ok_or(HostError::AccountUnavailable)?;
                return self.account_action(window, AccountAction::SignIn(edition));
            }
            CommandRoute::SignOut => {
                // The window signs out the account it showed; a window still showing an earlier
                // account signs out nothing.
                let epoch = {
                    let core = self.core.borrow();
                    if core.account.service().is_none() {
                        return Err(HostError::AccountUnavailable);
                    }
                    core.shown_epoch(window)
                };
                return self.account_action(window, AccountAction::SignOut { epoch });
            }
            CommandRoute::CollapseApproval => return self.core.borrow_mut().collapse_approval(window),
            CommandRoute::NewWindow => {
                let WindowSummary { locale, .. } = self.window(window).ok_or(HostError::UnknownWindow)?;
                // It looks like what is saved; the switch of the window it was opened from is of that one only.
                let opened = self.open_window_with(FIRST_PAGE, locale, None).window();
                self.core.borrow_mut().own::<SettingsScope>().keep_unsaved_scheme(window, opened);
            }
            CommandRoute::NewChat => return self.go_to_new_chat(window),
            CommandRoute::Trail(step) => return self.go_along(window, step),
            CommandRoute::Zoom(step) => self.core.borrow_mut().zoom(step),
            CommandRoute::FullScreen => self.core.borrow_mut().windows.ask_system(window, SystemAsk::FullScreen),
            CommandRoute::CheckForUpdates => return self.core.borrow_mut().ask_for_updates(window),
            CommandRoute::ExportLogs => return self.core.borrow_mut().export_logs(window),
            CommandRoute::Relaunch => return self.core.borrow_mut().relaunch(window),
            CommandRoute::BackUpChats => return self.core.borrow_mut().back_up_chats(window),
            CommandRoute::ExportChats => return self.core.borrow_mut().export_chats(window),
            CommandRoute::OpenBackups => return self.core.borrow_mut().open_backups(window),
            CommandRoute::UninstallHelp => self.core.borrow_mut().open_uninstall_help(window),
            CommandRoute::Licences => return self.core.borrow_mut().open_licences(window),
            CommandRoute::About => return self.core.borrow_mut().show_about(window, true),
            CommandRoute::ClearData => return self.core.borrow_mut().own::<ClearScope>().ask_what_to_clear(window),
        }
        Ok(())
    }

    /// The settings section `window` shows.
    pub fn settings_section(&self, window: WindowId) -> Option<SettingsSectionTab> {
        self.core.borrow().windows.get(&window).map(|state| state.parts.settings().section())
    }

    /// The Customization Center channel `window` shows, with the entry selected in it.
    pub fn customization_choice(
        &self,
        window: WindowId,
    ) -> Option<(feature_customization::CustomizationChannel, Option<feature_customization::ItemRef>)> {
        let core = self.core.borrow();
        let page = core.windows.get(&window)?.parts.extensions();
        Some((page.channel(), page.selected().cloned()))
    }

    /// The automation selected on `window`'s automations page.
    pub fn selected_automation(&self, window: WindowId) -> Option<codepuppy_contracts::entities::AutomationId> {
        self.core.borrow().windows.get(&window).and_then(|state| state.parts.automation().selected().cloned())
    }
}
