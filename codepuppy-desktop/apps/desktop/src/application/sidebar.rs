//! The sidebar of a window: what it lists, and what a press in it does.

use codepuppy_ui::host::KeyPlatform;
use codepuppy_ui::{CommandRegistry, I18nCatalog};

use super::*;
use crate::bindings::gone;
use crate::bindings::sidebar::{CHATS_SHOWN, ChatList, Projects};
use crate::navigation::TrailStep;
use crate::shell::SystemAsk;

impl HostCore {
    /// What stands left of the page of `window`, which is in `state`, under `settings`.
    pub(super) fn sidebar(&self, window: WindowId, state: &WindowState, settings: &SettingsSnapshot) -> Sidebar {
        let surface = state.summary.surface;
        let keybinds = settings.ui.as_ref().map(|ui| ui.value.keybinds.clone()).unwrap_or_default();
        let keys = CommandRegistry::from_overrides(&keybinds).spec(Command::ChatSearch, KeyPlatform::current());
        let sidebar = match surface.mode() {
            SurfaceMode::Chat => sidebar_binding::chats(self.chat_list(state), &I18nCatalog::new(state.summary.locale)),
            SurfaceMode::Extensions => {
                let project = self.chat_project(window).map(|(project, ..)| project);
                let shown = state.parts.extensions().channel();
                let language = customization::language(state.summary.locale);
                sidebar_binding::customization(shown, self.extensions.listed(), project.as_ref(), language)
            }
            SurfaceMode::Automations => {
                sidebar_binding::automations(&self.automation_side(state, settings), self.kernel.clock.now_utc())
            }
            SurfaceMode::Settings => {
                let (section, problems) = (state.parts.settings().section(), self.problems(state).len());
                let catalog = I18nCatalog::new(state.summary.locale);
                sidebar_binding::settings(surface, section, problems, &catalog)
            }
        };
        sidebar.with_search(keys)
    }

    /// The projects with their chats as `state` shows them. A host without an engine knows no others than
    /// those it was in itself.
    fn chat_list<'a>(&'a self, state: &'a WindowState) -> ChatList<'a> {
        let chats = self.conversation.snapshot();
        if self.server.engine().is_some() && !chats.projects.is_known() {
            return if self.server.chats_unread() { ChatList::Failed } else { ChatList::Loading };
        }
        let (layout, part) = (self.shell.layout(), state.parts.shell());
        let shown = |folder: &CanonicalDirectory| {
            let is_folded = layout.folded_projects.contains(folder);
            match part.expanded().contains(folder) {
                _ if is_folded => 0,
                true => usize::MAX,
                false => CHATS_SHOWN,
            }
        };
        let (archived, now) = (&layout.archived_projects, self.kernel.clock.now_utc());
        ChatList::Known(Projects {
            listed: chats.projects(archived, shown),
            folded: &layout.folded_projects,
            expanded: part.expanded(),
            archived: archived.iter().cloned().zip(chats.folder_names(archived)).collect(),
            shown: state.chat.as_ref().and_then(|chat| chat.session.as_ref()),
            now,
            offset_minutes: self.shell.offset_at(now),
        })
    }

    /// Asks the engine again which projects and chats there are; the list is loading until then.
    fn retry_chats(&mut self, window: WindowId) -> Result<(), HostError> {
        self.server.chats_are_due();
        self.windows.redraw(window);
        let asked = self.look_for_chats(window);
        if asked.is_err() {
            self.chats_unlisted(None);
        }
        asked
    }
}

impl DesktopHost {
    /// Takes a press on the sidebar of `window`, as its last frame drew it.
    pub fn sidebar_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let target = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            state.pressed(|drawn| drawn.sidebar.target(intent)).cloned()
        };
        target.map_or(Ok(()), |target| self.go_to_target(window, target))
    }

    /// Does what `target` names.
    pub(super) fn go_to_target(&self, window: WindowId, target: SidebarTarget) -> Result<(), HostError> {
        match target {
            target if !self.accepts(window, target.depends_on()) => {}
            SidebarTarget::Page(surface) => self.core.borrow_mut().enter_page(window, surface),
            SidebarTarget::Section(section) => {
                self.set_surface(window, Surface::Settings);
                return self.settings_intent(window, section.intent());
            }
            SidebarTarget::Back => {
                let before = self.core.borrow().windows.get(&window).map(|state| state.parts.shell().before_settings());
                self.set_surface(window, before.ok_or(HostError::UnknownWindow)?);
            }
            SidebarTarget::NewChat(None) => return self.go_home(window),
            SidebarTarget::NewChat(folder) => return self.go_to_chat_in(window, folder, None),
            SidebarTarget::Chat(session) => {
                let folder = self.core.borrow().conversation.snapshot().chat_folder(&session).cloned();
                return self.go_to_chat_in(window, folder, Some(session));
            }
            SidebarTarget::Search => return self.core.borrow_mut().open_palette(window),
            SidebarTarget::AddProject => return self.run_command(window, Command::WorkspaceChoose),
            SidebarTarget::Rename(session) => return self.core.borrow_mut().ask_for_name(window, session),
            SidebarTarget::Copy(session) => return self.core.borrow_mut().copy_chat(window, session),
            SidebarTarget::Delete(session) => return self.core.borrow_mut().ask_to_delete(window, session),
            SidebarTarget::ShowAll(folder) => {
                return self.core.borrow_mut().own::<ShellScope>().show_all_chats(window, folder);
            }
            SidebarTarget::Arrange(change) => self.core.borrow_mut().arrange(change),
            SidebarTarget::Retry => return self.core.borrow_mut().retry_chats(window),
            SidebarTarget::Channel(channel) => {
                return self.customization_action(window, CustomizationAction::SelectChannel(channel));
            }
            SidebarTarget::Package(package) => {
                self.core.borrow_mut().own::<ExtensionsScope>().open_package(window, package);
            }
            SidebarTarget::RereadPackages => return self.core.borrow_mut().retry_extensions(),
            SidebarTarget::Automation(id) => {
                self.core.borrow_mut().own::<AutomationScope>().select_automation(window, Some(id))
            }
            SidebarTarget::NewAutomation => {
                self.automation_action(window, AutomationAction::StartNew)?;
                let ask = SystemAsk::Focus(feature_automation::TextInput::Sentence.key());
                self.core.borrow_mut().windows.ask_system(window, ask);
            }
            SidebarTarget::Automations(filter) => {
                return self.automation_action(window, AutomationAction::Filter(filter));
            }
            SidebarTarget::PauseAutomations(rest) => {
                return self.core.borrow_mut().pause_automations(window, rest);
            }
            SidebarTarget::StartAtLogin(starts) => return self.core.borrow_mut().start_at_login(window, starts),
            SidebarTarget::AllowLogin => return self.core.borrow_mut().allow_start_at_login(window),
        }
        Ok(())
    }

    /// Shows a new chat in `window` that is of no project: in the default folder, where there is one.
    pub(super) fn go_home(&self, window: WindowId) -> Result<(), HostError> {
        let folder = self.core.borrow().workspace.default_folder().cloned();
        self.set_surface(window, Surface::Conversation);
        // The default folder is open to whatever works for the user without being a project.
        let is_project = folder.is_none();
        self.enter_chat_in(window, folder, None, is_project)
    }

    /// Shows a new chat in `window`, in the folder it is in.
    pub(super) fn go_to_new_chat(&self, window: WindowId) -> Result<(), HostError> {
        if self.chat(window).is_none() {
            return self.go_home(window);
        }
        self.set_surface(window, Surface::Conversation);
        self.go_to_chat_in(window, None, None)
    }

    /// Shows the chat `window` was in before the one it is in, or after it. Without any it stays.
    pub(super) fn go_along(&self, window: WindowId, step: TrailStep) -> Result<(), HostError> {
        let beside = self.core.borrow_mut().own::<ShellScope>().stop_beside(window, step);
        let Some((folder, session)) = beside else { return Ok(()) };
        self.set_surface(window, Surface::Conversation);
        self.enter_chat_in(window, Some(folder), session, false)
    }

    /// Takes a press on the page that stands for a chat that is gone.
    pub(super) fn gone_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        match intent {
            UiIntent::Command(gone::HOME) => self.go_home(window),
            UiIntent::Command(gone::NEW_CHAT) => self.go_to_new_chat(window),
            _ => Ok(()),
        }
    }

    /// Shows the chat `session` in `window`, or a new one, in `folder`: the one the window is in without any.
    pub(super) fn go_to_chat_in(
        &self,
        window: WindowId,
        folder: Option<CanonicalDirectory>,
        session: Option<SessionId>,
    ) -> Result<(), HostError> {
        self.enter_chat_in(window, folder, session, true)
    }

    /// [`Self::go_to_chat_in`], where the user went there `by_user`: the folder is a project of theirs then. Whoever
    /// only goes back or on finds each folder as it was.
    fn enter_chat_in(
        &self,
        window: WindowId,
        folder: Option<CanonicalDirectory>,
        session: Option<SessionId>,
        by_user: bool,
    ) -> Result<(), HostError> {
        let current = self.chat(window).map(|chat| chat.directory);
        let Some(folder) = folder.filter(|folder| current.as_ref() != Some(folder)) else {
            if by_user {
                self.core.borrow_mut().takes_folder(window);
            }
            return self.conversation_action(
                window,
                session.map_or(ConversationAction::NewChat, ConversationAction::OpenChat),
            );
        };
        let route =
            DeepLinkRoute::OpenChat { directory: Some(folder.as_str().to_owned()), session_id: session, prompt: None };
        match self.core.borrow_mut().deliver(window, route, by_user) {
            LinkOutcome::Refused(_) => Err(HostError::NoWorkspace),
            _ => Ok(()),
        }
    }
}
