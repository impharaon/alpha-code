//! Frame projection: what one window draws now, recorded as what it showed.

use super::*;
use crate::windows::PresentedWorkspace;

/// Why the last send from the chat of a window went nowhere. The conversation page itself shows only
/// what became of a prompt that left; the models page has a notice of its own for this.
fn unsent(state: &WindowState, models: &ModelsSnapshot) -> Option<HostError> {
    let stopped = (state.summary.surface == Surface::Conversation).then(|| models::stopped_send(state, models))??;
    match stopped {
        SendNotice::Blocked(reason) => Some(HostError::OperationRefused(codepuppy_ui::Message::send_block(reason))),
        SendNotice::EngineOffline => Some(ControlFailure::EngineOffline.into()),
        SendNotice::NodeMissing => Some(HostError::OperationRefused(codepuppy_ui::Message::ConversationNodeMissing)),
        SendNotice::EngineIncomplete => {
            Some(HostError::OperationRefused(codepuppy_ui::Message::ConversationEngineIncomplete))
        }
        SendNotice::Rejected(_) | SendNotice::Unconfirmed(_) => None,
    }
}

impl HostCore {
    /// The page of `window` and, of the workspace page, what it is drawn from; `models` is its own
    /// resolution ([`HostCore::window_models`]).
    fn page(
        &self,
        window: WindowId,
        settings: &SettingsSnapshot,
        models: &ModelsSnapshot,
    ) -> Option<(Node, Option<PresentedWorkspace>)> {
        let state = self.windows.get(&window)?;
        let mut workspace = None;
        let mut page = match state.summary.surface {
            Surface::Conversation => feature_conversation::view(&self.conversation_props(window, state)),
            Surface::Models => feature_models::view(&self.models_props(window, state, settings, models)),
            Surface::Workspace => {
                let props = self.workspace_page_props(window, state);
                let page = feature_workspace::view(&props);
                let shown = state.chat.as_ref().map(|chat| chat.workspace.clone());
                workspace = Some(PresentedWorkspace { workspace: shown, props });
                page
            }
            Surface::Customization => feature_customization::view(&self.customization_props(window, state)),
            Surface::Automations => feature_automation::view(&self.automation_props(state)),
            Surface::Settings => feature_settings::view(&self.settings_props(state, settings, models)),
            Surface::Account => feature_account::view(&self.account_page(window, settings)),
        };
        if let Some((field, preedit)) = &state.page_composing {
            show_composition(&mut page, field, preedit);
        }
        Some((page, workspace))
    }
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
    /// The page tree `window` would render now.
    pub fn page(&self, window: WindowId) -> Option<Node> {
        let core = self.core.borrow();
        let settings = core.settings.shared_snapshot();
        core.page(window, &settings, &core.window_models(window)).map(|(page, _)| page)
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
        core.kernel.diagnostics.frame().watch_current_thread();
        core.kernel.diagnostics.enter_phase(codepuppy_contracts::runtime::StartupPhase::L1);
        if let Some(state) = core.windows.get_mut(&window)
            && !state.links_ready
        {
            state.links_ready = true;
            state.opening.extend(core.links.mark_ready(window).into_iter().map(Opening::Link));
            core.open_waiting(window);
        }
        let settings = core.settings.shared_snapshot();
        let ui = ui_value(&settings);
        let models = core.window_models(window);
        let state = core.windows.get(&window);
        let failure = state.and_then(|state| state.job_error.clone().or_else(|| unsent(state, &models)));
        let status = status_binding::view(&status_binding::summary(&models, &settings), failure.as_ref());
        let (page, workspace) = core.page(window, &settings, &models).unzip();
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
        let Some(state) = core.windows.get_mut(&window) else {
            let look = DesktopTheme::for_env(ui.appearance.color_scheme, env, ui.appearance.font_size);
            return Frame::Closed { locale: core.kernel.locale, theme: look.with_fonts(&ui.appearance) };
        };
        let summary = state.summary;
        let scheme = state.scheme(settings.ui.as_ref().map(|ui| ui.value.appearance.color_scheme));
        let theme = DesktopTheme::for_env(scheme, env, ui.appearance.font_size).with_fonts(&ui.appearance);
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
            elicitation,
            chats,
            workspace: workspace.flatten().map(Arc::new),
        });
        state.rendered_generation = generation;
        state.is_changed = false;
        Frame::Open(Box::new(OpenFrame { summary, theme, page, status, account_epoch }))
    }
}

#[cfg(test)]
mod tests;
