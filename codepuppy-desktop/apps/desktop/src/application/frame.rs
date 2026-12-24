//! Frame projection: what one window draws now, recorded as what it showed.

use codepuppy_ui::{Columns, I18nCatalog};

use super::*;
use crate::windows::{PresentedSettings, PresentedWorkspace};

impl HostCore {
    /// What every place of `window` shows now under `settings`, with what the rail and the sidebar are drawn
    /// from. All of it is of that one revision, which whoever asks has read.
    fn places(&self, window: WindowId, settings: &SettingsSnapshot) -> Option<Places> {
        let state = self.windows.get(&window)?;
        let models = self.window_models(window, settings);
        let workspace = state.shows(Surface::Workspace).then(|| PresentedWorkspace {
            workspace: state.chat.as_ref().map(|chat| chat.workspace.clone()),
            props: self.workspace_page_props(window, state),
        });
        let page = match state.summary.surface {
            Surface::Settings => Some(PresentedPage::Settings(Box::new(PresentedSettings {
                rules: state.parts.approvals().saved_rules().cloned(),
                props: self.settings_props(state, settings, &models),
            }))),
            Surface::Models => {
                Some(PresentedPage::Models(Box::new(self.models_props(window, state, settings, &models))))
            }
            Surface::Customization => {
                Some(PresentedPage::Customization(Box::new(self.customization_props(window, state))))
            }
            Surface::Automations => Some(PresentedPage::Automations(Box::new(self.automation_props(state)))),
            Surface::Conversation | Surface::Workspace | Surface::Account => None,
        };
        let sidebar = self.sidebar(state);
        let drawing = Drawing {
            window,
            state,
            models: &models,
            workspace: workspace.as_ref(),
            page: page.as_ref(),
            sidebar: &sidebar,
        };
        let mut nodes: BTreeMap<Place, Node> =
            Place::ALL.into_iter().filter_map(|place| Some((place, self.draw(place, &drawing, settings)?))).collect();
        if let Some((field, preedit)) = &state.page_composing {
            nodes.values_mut().for_each(|node| show_composition(node, field, preedit));
        }
        Some(Places { nodes, workspace, page, sidebar })
    }

    /// What the avatar shows and is read as.
    fn avatar(&self, locale: Locale) -> (String, String) {
        let account = self.account.service();
        account_binding::avatar(account.map(|account| account.snapshot()).as_ref(), &I18nCatalog::new(locale))
    }

    /// The title of `state`, in its title bar.
    fn title(&self, state: &WindowState) -> String {
        let catalog = I18nCatalog::new(state.summary.locale);
        let surface = state.summary.surface;
        let page = catalog.text(match surface {
            Surface::Settings => state.parts.settings().section().message(),
            surface => surface.label(),
        });
        match surface.mode() {
            SurfaceMode::Settings => format!("{} › {page}", catalog.text(Message::SettingsTitle)),
            SurfaceMode::Chat => self.chat_title(state).unwrap_or_else(|| page.to_owned()),
            SurfaceMode::Extensions | SurfaceMode::Automations => page.to_owned(),
        }
    }
}

/// The trees of one window by the place each stands in.
struct Places {
    nodes: BTreeMap<Place, Node>,
    workspace: Option<PresentedWorkspace>,
    page: Option<PresentedPage>,
    sidebar: Sidebar,
}

/// Shows the input method's open composition after the text of the editable field keyed `field`.
fn show_composition(node: &mut Node, field: &str, composition: &str) {
    match node {
        Node::Column { children, .. } | Node::Row { children, .. } | Node::Section { children, .. } => {
            children.iter_mut().for_each(|child| show_composition(child, field, composition));
        }
        Node::Textbox { key, preedit, .. } if *key == field => *preedit = Some(composition.to_owned()),
        Node::TextInput { key, label_message, value, editable: true, .. } if *key == field => {
            *node = Node::Textbox {
                key,
                message: label_message,
                value: std::mem::take(value),
                preedit: Some(composition.to_owned()),
            };
        }
        _ => {}
    }
}

impl DesktopHost {
    /// The page tree `window` would render now; with the rail open beside it, both.
    pub fn page(&self, window: WindowId) -> Option<Node> {
        let core = self.core.borrow();
        let mut nodes = core.places(window, &core.settings.shared_snapshot())?.nodes;
        let page = nodes.remove(&Place::Page)?;
        Some(match nodes.remove(&Place::Rail) {
            Some(rail) => Node::Column { key: "app/pages", children: vec![page, rail] },
            None => page,
        })
    }

    /// What `place` of `window` would show now.
    pub fn place(&self, window: WindowId, place: Place) -> Option<Node> {
        let core = self.core.borrow();
        core.places(window, &core.settings.shared_snapshot())?.nodes.remove(&place)
    }
}

/// What one frame of a window draws.
pub(crate) enum Frame {
    /// The window was closed; it draws nothing until Rune drops it.
    Closed {
        locale: Locale,
        theme: DesktopTheme,
    },
    Open(Box<OpenFrame>),
}

/// What an open window draws: its places under its own theme, its columns, and the account epoch its
/// account presses carry.
pub(crate) struct OpenFrame {
    pub(crate) summary: WindowSummary,
    pub(crate) theme: DesktopTheme,
    pub(crate) title: String,
    /// What the avatar shows and is read as.
    pub(crate) account: (String, String),
    pub(crate) columns: Columns,
    pub(crate) places: BTreeMap<Place, Node>,
    pub(crate) account_epoch: AccountEpoch,
}

impl DesktopHost {
    /// Projects `window` for one frame and records it as what the window showed: its next edits
    /// are based on it and its account presses carry its account epoch. On its first frame a
    /// window takes the deep-link stream and what waited for it. `width` is how wide the window is.
    pub(crate) fn present(&self, window: WindowId, env: Env, width: f32) -> Frame {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.mark(StartupMilestone::FirstFrame);
        core.kernel.diagnostics.frame().watch_current_thread();
        core.kernel.diagnostics.enter_phase(codepuppy_contracts::runtime::StartupPhase::L1);
        if let Some(state) = core.windows.get_mut(&window)
            && !state.links_ready
        {
            state.links_ready = true;
            state.opening.extend(core.links.mark_ready(window).into_iter().map(Opening::Link));
            core.open_waiting(window);
        }
        if let Some(state) = core.windows.get_mut(&window) {
            state.columns.fit(width);
        }
        let settings = core.settings.shared_snapshot();
        let ui = ui_value(&settings);
        let places = core.places(window, &settings);
        let title = core.windows.get(&window).map(|state| core.title(state));
        let locale = core.windows.get(&window).map_or(core.kernel.locale, |state| state.summary.locale);
        let account = core.avatar(locale);
        let generation = core.kernel.generation;
        let account_epoch = core.account.service().map(|account| account.snapshot().epoch);
        let published_epoch = core.account.epoch();
        let approval = core
            .windows
            .get(&window)
            .and_then(|state| core.approvals.view().shown_in(state))
            .map(PendingApproval::presented);
        let elicitation = core.elicitation_in(window).map(|asked| asked.prompt.id.clone());
        let chats = core.windows.get(&window).and_then(|state| core.past_chats(state));
        let draft = core.draft_key(window);
        let (Some(state), Some(places)) = (core.windows.get_mut(&window), places) else {
            let look = DesktopTheme::for_env(ui.appearance.color_scheme, env, ui.appearance.font_size);
            return Frame::Closed { locale: core.kernel.locale, theme: look.with_fonts(&ui.appearance) };
        };
        let summary = state.summary;
        let scheme = state.scheme(settings.ui.as_ref().map(|ui| ui.value.appearance.color_scheme));
        let theme = DesktopTheme::for_env(scheme, env, ui.appearance.font_size).with_fonts(&ui.appearance);
        let account_epoch = account_epoch.unwrap_or(published_epoch);
        state.presented = Some(Arc::new(Presented {
            surface: summary.surface,
            theme,
            system_dark: env.system_dark,
            settings: settings.ui.clone(),
            account_epoch,
            followup: ui.general.followup,
            font_size: ui.appearance.font_size,
            places: places.nodes.clone(),
            approval,
            elicitation,
            chats,
            draft,
            sidebar: places.sidebar,
            workspace: places.workspace,
            page: places.page,
        }));
        state.rendered_generation = generation;
        state.is_changed = false;
        let (title, columns, places) = (title.unwrap_or_default(), state.columns, places.nodes);
        Frame::Open(Box::new(OpenFrame { summary, theme, title, account, columns, places, account_epoch }))
    }
}

#[cfg(test)]
mod tests;
