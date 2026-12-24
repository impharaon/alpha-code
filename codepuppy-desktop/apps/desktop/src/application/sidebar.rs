//! The sidebar of a window: what it lists, and where a press on it leads.

use super::*;

impl HostCore {
    /// What stands left of the page of `state`.
    pub(super) fn sidebar(&self, state: &WindowState) -> Sidebar {
        let surface = state.summary.surface;
        match surface.mode() {
            SurfaceMode::Chat => {
                let shown = state.chat.as_ref().and_then(|chat| chat.session.as_ref());
                sidebar_binding::chats(self.chats_of(state, ""), shown)
            }
            SurfaceMode::Extensions => Sidebar::named(Message::NavCustomization),
            SurfaceMode::Automations => Sidebar::named(Message::NavAutomations),
            SurfaceMode::Settings => sidebar_binding::settings(surface, state.parts.settings().section()),
        }
    }
}

impl DesktopHost {
    /// Takes a press on the sidebar of `window`, as its last frame drew it.
    pub fn sidebar_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let UiIntent::Choose { listbox, index } = intent else {
            return match intent {
                UiIntent::Command(sidebar_binding::NEW_CHAT) => {
                    self.conversation_action(window, ConversationAction::NewChat)
                }
                _ => Ok(()),
            };
        };
        let target = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let drawn = state.presented.as_ref().and_then(|presented| presented.sidebar.target(listbox, index));
            drawn.cloned()
        };
        match target {
            Some(SidebarTarget::Page(surface)) => {
                self.set_surface(window, surface);
                Ok(())
            }
            Some(SidebarTarget::Section(section)) => {
                self.set_surface(window, Surface::Settings);
                self.settings_intent(window, section.intent())
            }
            Some(SidebarTarget::Chat(session)) => {
                self.conversation_action(window, ConversationAction::OpenChat(session))
            }
            None => Ok(()),
        }
    }
}
