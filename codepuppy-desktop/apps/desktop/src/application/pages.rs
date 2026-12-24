//! The places of a window and what stands in them: the one file a page hangs in. [`HostCore::draw`] says
//! what a place shows now and [`DesktopHost::take`] where a press on it goes; the window frame draws every
//! place that has something and needs no change for it (`apps/desktop/README.md`).

use super::*;
use crate::windows::PresentedWorkspace;

/// A place of the window frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// The page in the middle.
    Page,
    /// Beside the chat, at the right: files, changes, terminal and preview.
    Rail,
    /// Left of the page: where its mode leads.
    Sidebar,
    /// The right end of the title bar.
    Tools,
    /// The lower right corner: what became of something the user does not see on the page.
    Notices,
    /// Above everything, until it is answered.
    Dialog,
}

impl Place {
    pub const ALL: [Place; 6] = [Place::Page, Place::Rail, Place::Sidebar, Place::Tools, Place::Notices, Place::Dialog];
}

/// What the places of one window are drawn from in one frame.
pub(super) struct Drawing<'a> {
    pub(super) window: WindowId,
    pub(super) state: &'a WindowState,
    pub(super) settings: &'a SettingsSnapshot,
    /// The models as this window resolves them ([`HostCore::window_models`]).
    pub(super) models: &'a ModelsSnapshot,
    /// What the rail is drawn from, while it is open.
    pub(super) workspace: Option<&'a PresentedWorkspace>,
    /// Where the sidebar leads.
    pub(super) sidebar: &'a Sidebar,
}

impl HostCore {
    /// What `place` shows; `None` leaves it out of the window.
    pub(super) fn draw(&self, place: Place, drawing: &Drawing<'_>) -> Option<Node> {
        match place {
            Place::Page => self.draw_page(drawing.state.summary.surface, drawing),
            Place::Rail => self.draw_page(Surface::Workspace, drawing),
            Place::Sidebar if drawing.state.summary.surface == Surface::Automations => {
                let props = self.automation_props(drawing.state);
                let part = feature_automation::Part::Side;
                Some(feature_automation::view(&feature_automation::ViewProps { part, ..props }))
            }
            Place::Sidebar => Some(sidebar_binding::view(drawing.sidebar)),
            Place::Notices => {
                let state = drawing.state;
                let failure = state.job_error.clone().or_else(|| unsent(state, drawing.models));
                failure.map(|failure| status_binding::view(&failure))
            }
            Place::Tools | Place::Dialog => None,
        }
    }

    /// The page `surface`.
    fn draw_page(&self, surface: Surface, drawing: &Drawing<'_>) -> Option<Node> {
        let Drawing { window, state, settings, models, .. } = *drawing;
        Some(match surface {
            Surface::Conversation => feature_conversation::view(&self.conversation_props(window, state)),
            Surface::Models => feature_models::view(&self.models_props(window, state, settings, models)),
            Surface::Workspace => feature_workspace::view(&drawing.workspace?.props),
            Surface::Customization => feature_customization::view(&self.customization_props(window, state)),
            Surface::Automations => feature_automation::view(&self.automation_props(state)),
            Surface::Settings => feature_settings::view(&self.settings_props(state, settings, models)),
            Surface::Account => feature_account::view(&self.account_page(window, settings)),
        })
    }
}

impl DesktopHost {
    /// Takes a press on `place` of `window`, which showed the page `surface`. A refused one leaves the
    /// domains as they were, and the window says why.
    pub(crate) fn take(&self, window: WindowId, place: Place, surface: Surface, intent: UiIntent) {
        // Where the layout has the view of the operating system is no press.
        if let UiIntent::Placed { x, y, width, height, .. } = intent {
            if place == Place::Rail {
                self.place_preview(window, NativeBounds { x, y, width, height });
            }
            return;
        }
        let taken = match place {
            Place::Page => self.take_on_page(window, surface, intent),
            Place::Rail => self.take_on_page(window, Surface::Workspace, intent),
            Place::Sidebar if surface == Surface::Automations => self.automation_intent(window, intent),
            Place::Sidebar => self.sidebar_intent(window, intent),
            Place::Tools | Place::Notices | Place::Dialog => Ok(()),
        };
        self.record_intent_result(window, taken);
    }

    /// Takes a press on the page `surface`.
    fn take_on_page(&self, window: WindowId, surface: Surface, intent: UiIntent) -> Result<(), HostError> {
        match surface {
            Surface::Conversation => self.conversation_intent(window, intent),
            Surface::Models => self.models_intent(window, intent),
            Surface::Workspace => self.workspace_intent(window, intent),
            Surface::Customization => self.customization_intent(window, intent),
            Surface::Automations => self.automation_intent(window, intent),
            Surface::Settings => self.settings_intent(window, intent),
            Surface::Account => self.account_intent(window, intent),
        }
    }
}

/// Why the last send from the chat of a window went nowhere. The conversation page itself shows only what
/// became of a prompt that left; the models page has a notice of its own for this.
fn unsent(state: &WindowState, models: &ModelsSnapshot) -> Option<HostError> {
    let stopped = state.shows(Surface::Conversation).then(|| models::stopped_send(state, models))??;
    match stopped {
        SendNotice::Blocked(reason) => Some(HostError::OperationRefused(Message::send_block(reason))),
        SendNotice::EngineOffline => Some(ControlFailure::EngineOffline.into()),
        SendNotice::EngineStuck => Some(HostError::OperationRefused(Message::ConversationEngineStuck)),
        SendNotice::NodeMissing => Some(HostError::OperationRefused(Message::ConversationNodeMissing)),
        SendNotice::EngineIncomplete => Some(HostError::OperationRefused(Message::ConversationEngineIncomplete)),
        SendNotice::Held | SendNotice::Rejected(_) | SendNotice::Unconfirmed(_) => None,
    }
}
