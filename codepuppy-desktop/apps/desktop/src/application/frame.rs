//! Frame projection: what one window draws now, recorded as what it showed.

use super::*;

impl HostCore {
    pub(super) fn page(&self, window: WindowId, settings: &SettingsSnapshot) -> Option<Node> {
        let state = self.windows.get(&window)?;
        Some(match state.summary.surface {
            Surface::Conversation => feature_conversation::view(&self.conversation_props(window, state)),
            Surface::Models => {
                let mut props = self.models_props(window, state, settings);
                props.picker = state.summary.picker_open.then(|| self.picker_props(state));
                feature_models::view(&props)
            }
            Surface::Workspace => feature_workspace::view(&self.workspace_page_props(window, state)),
            Surface::Customization => feature_customization::view(&self.customization_props(window, state)),
            Surface::Automations => feature_automation::view(&self.automation_props(state)),
            Surface::Settings => feature_settings::view(&self.settings_props(state, settings)),
            Surface::Account => feature_account::view(&self.account_props(settings)),
        })
    }
}

impl DesktopHost {
    /// The page tree `window` would render now.
    pub fn page(&self, window: WindowId) -> Option<Node> {
        let core = self.core.borrow();
        let settings = core.settings.shared_snapshot();
        core.page(window, &settings)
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

/// What an open window draws: its page under its own theme, the status bar, and the account epoch
/// its account presses carry.
pub(crate) struct OpenFrame {
    pub(crate) summary: WindowSummary,
    pub(crate) theme: DesktopTheme,
    pub(crate) page: Node,
    pub(crate) status: Node,
    pub(crate) account_epoch: AccountEpoch,
}

impl DesktopHost {
    /// Projects `window` for one frame and records it as what the window showed: its next edits
    /// are based on it and its account presses carry its account epoch. On its first frame a
    /// window takes the deep-link stream and what waited for it.
    pub(crate) fn present(&self, window: WindowId, env: Env) -> Frame {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.mark(StartupMilestone::FirstFrame);
        if let Some(state) = core.windows.get_mut(&window)
            && !state.links_ready
        {
            state.links_ready = true;
            for route in core.app.deep_links.mark_ready(window) {
                core.land(window, route);
            }
        }
        let settings = core.settings.shared_snapshot();
        let ui = ui_value(&settings);
        let failure = core.windows.get(&window).and_then(|state| state.job_error.as_ref());
        let status = status_binding::view(&status_binding::summary(core.models.snapshot(), &settings), failure);
        let page = core.page(window, &settings);
        let generation = core.generation;
        let account_epoch = core.account.host.as_ref().map(|account| account.service.snapshot().epoch);
        let published_epoch = core.account.published_epoch;
        let approval = core
            .windows
            .get(&window)
            .and_then(|state| state.chat.as_ref())
            .and_then(|chat| chat.session.as_ref())
            .and_then(|session| core.approvals.view.first_for(session))
            .map(PendingApproval::presented);
        let Some(state) = core.windows.get_mut(&window) else {
            let theme = DesktopTheme::for_env(ThemeChoice::System, env, ui.appearance.font_size);
            return Frame::Closed { locale: core.locale, theme };
        };
        let summary = state.summary;
        let theme = DesktopTheme::for_env(summary.theme, env, ui.appearance.font_size);
        let page = page.unwrap_or(Node::Column { key: "app/empty", children: Vec::new() });
        let account_epoch = account_epoch.unwrap_or(published_epoch);
        state.presented = Some(Presented {
            surface: summary.surface,
            theme,
            system_dark: env.system_dark,
            settings: settings.ui.clone(),
            account_epoch,
            followup: ui.general.followup,
            font_size: ui.appearance.font_size,
            page: page.clone(),
            status: status.clone(),
            approval,
        });
        state.rendered_generation = generation;
        Frame::Open(Box::new(OpenFrame { summary, theme, page, status, account_epoch }))
    }
}
