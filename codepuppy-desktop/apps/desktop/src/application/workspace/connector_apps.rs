//! What the connectors do beside the calls of the assistant: the tasks they go on with, and the views they have for
//! results. Whoever asks the engine for them is outside, and `codepuppy-preview` says which view opens, whose it is and
//! which one may ask; here the windows are gone through and the presses of the user handed on.

use codepuppy_contracts::entities::{McpAppViewId, PreviewResourceRef};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_engine::connector_runtime::{ConnectorNews, ConnectorTask};
use codepuppy_preview::{ConnectorView, Picture, ShownView, call_of_view, is_open_in};
use codepuppy_ui::ColorMode;

use super::*;

/// Asks the engine about its connectors and keeps what it says. Nothing here waits for it: what is news wakes the
/// host.
pub trait ConnectorAppsPort: Send + Sync {
    /// Calls `wake` from now on, on whichever thread has news.
    fn wakes(&self, wake: Box<dyn Fn() + Send + Sync>);
    /// Whether anything changed since this was asked last.
    fn take_news(&self) -> bool;
    /// The engine of `generation` tells what happened at its connectors.
    fn told(&self, generation: EngineGeneration, news: ConnectorNews);
    /// What is known of the tasks of `chat`. The engine that runs is asked for them until it said which there are.
    fn tasks_of(&self, chat: &SessionId) -> Vec<ConnectorTask>;
    /// The icon of `tool` of `connector` in `chat`, whose folder that is, for a dark window or a light one. The engine that
    /// runs is asked for those of the connector until it said which there are.
    fn icon(&self, folder: &CanonicalDirectory, connector: &str, tool: &str, is_dark: bool) -> Option<Picture>;
    /// Has the connector end the task `id`. What becomes of it is news.
    fn end_task(&self, id: &str);
    /// The views the windows are on now, whether their page is seen or not: the others end, and one that is new is
    /// asked of its connector.
    fn show_views(&self, shown: &[ShownView]);
    /// How far `view` is.
    fn view(&self, view: &McpAppViewId) -> Option<ConnectorView>;
    /// The user knows that `view` was kept from an address.
    fn is_known_to_be_blocked(&self, view: &McpAppViewId);
    /// Asks for a `view` that failed or ended again.
    fn open_again(&self, view: &McpAppViewId);
}

/// Whether the window is a dark one.
fn is_dark(state: &WindowState) -> bool {
    state.presented.as_ref().is_some_and(|drawn| drawn.theme.mode == ColorMode::Dark)
}

/// Whether the chat `view` belongs to has its call.
pub(super) fn has_view(session: &codepuppy_session::Snapshot, view: &McpAppViewId) -> bool {
    let Some((chat, call)) = call_of_view(view) else { return false };
    session.timeline(&chat).is_some_and(|chat| chat.viewed_calls().any(|(viewed, _)| viewed == call))
}

impl WorkspaceScope {
    /// Takes in what happened at the connectors. Returns whether anything did.
    pub(in crate::application) fn follow_connector_apps(&self) -> bool {
        self.connector_apps().is_some_and(|apps| apps.take_news())
    }

    /// The tasks connectors go on with in `chat`.
    pub(in crate::application) fn connector_tasks(&self, chat: &SessionId) -> Vec<ConnectorTask> {
        self.connector_apps().map(|apps| apps.tasks_of(chat)).unwrap_or_default()
    }

    /// The user ends the task `id`.
    pub(in crate::application) fn end_connector_task(&self, id: &str) {
        if let Some(apps) = self.connector_apps() {
            apps.end_task(id);
        }
    }

    /// The icon of `tool` of `connector` for the chat in the window of `state`.
    pub(in crate::application) fn connector_icon(
        &self,
        state: &WindowState,
        connector: &str,
        tool: &str,
    ) -> Option<Picture> {
        let folder = &state.chat.as_ref()?.directory;
        self.connector_apps()?.icon(folder, connector, tool, is_dark(state))
    }

    /// How far the view of a connector is that `window` is on.
    pub(super) fn connector_view(&self, window: WindowId) -> Option<ConnectorView> {
        let (view, _) = self.connector_view_in(window)?;
        // What nobody asked for yet opens with the next look.
        Some(self.connector_apps()?.view(&view).unwrap_or_default())
    }

    /// The user knows that the view in `window` was kept from an address.
    pub(super) fn know_view_blocked(&self, window: WindowId) {
        if let (Some(apps), Some((view, _))) = (self.connector_apps(), self.connector_view_in(window)) {
            apps.is_known_to_be_blocked(&view);
        }
    }
}

impl Own<'_, WorkspaceScope> {
    /// What `window` opens for `resource`: every window has a view of a connector of its own, and one that is gone is
    /// asked for again.
    pub(super) fn own_view(&mut self, window: WindowId, resource: PreviewResourceRef) -> PreviewResourceRef {
        let PreviewResourceRef::McpAppView { view_id } = &resource else { return resource };
        let Some(view_id) = self.window(window).and_then(|part| part.new_views.opens(window, view_id)) else {
            return resource;
        };
        if let Some(apps) = self.connector_apps() {
            apps.open_again(&view_id);
        }
        PreviewResourceRef::McpAppView { view_id }
    }
}

impl HostCore {
    /// Has every window that is on the view of a connector have it, and every other view ended. A view belongs to its
    /// chat: a window that left that has it no more. One of a call that just ended opens beside its chat by itself.
    pub(in crate::application) fn follow_connector_views(&mut self) {
        let Some(apps) = self.workspace.connector_apps().cloned() else { return };
        let now = self.kernel.clock.now_utc();
        let mut shown = Vec::new();
        for window in self.windows.ids() {
            if let Some(view) = self.new_connector_view(window, now) {
                self.show_preview(window, PreviewResourceRef::McpAppView { view_id: view }).ok();
                self.switch_surface(window, Surface::Workspace);
                self.windows.redraw(window);
            }
            let Some(state) = self.windows.get(&window) else { continue };
            let Some((view, room)) = self.workspace.connector_view_in(window) else { continue };
            let view = ShownView { view, is_dark: is_dark(state), room };
            if view.is_of(state.chat.as_ref().and_then(|chat| chat.session.as_ref())) {
                shown.push(view);
            } else {
                self.close_preview(window).ok();
                self.windows.redraw(window);
            }
        }
        apps.show_views(&shown);
        self.only_open_views_ask(|asks| is_open_in(&shown, asks, |view| apps.view(view)));
    }

    /// Another account is signed in: no window is on the view of a connector any more. The chat keeps what its button
    /// opens it from again.
    pub(in crate::application) fn close_connector_views(&mut self) {
        for window in self.windows.ids() {
            let pane = self.workspace.pane(window);
            let shown = pane.as_ref().and_then(|pane| pane.current()).map(|entry| &entry.resource);
            if matches!(shown, Some(PreviewResourceRef::McpAppView { .. })) {
                self.close_preview(window).ok();
                self.windows.redraw(window);
            }
        }
    }

    /// The view that opens by itself in `window` at `now`. While the window is on another page, or a file is edited where
    /// it would go, there is no place for it.
    fn new_connector_view(&mut self, window: WindowId, now: UtcTimestamp) -> Option<McpAppViewId> {
        let state = self.windows.get(&window)?;
        let chat = state.chat.as_ref().and_then(|chat| chat.session.clone());
        let is_no_place = !state.shows(Surface::Conversation) || self.is_edited_beside(window);
        let timeline = chat.as_ref().and_then(|chat| self.conversation.snapshot().timeline(chat));
        let ended = timeline.filter(|_| !is_no_place).into_iter().flat_map(|timeline| timeline.viewed_calls());
        let ended: Vec<_> = ended.filter_map(|(call, ended)| Some((call.to_owned(), ended?))).collect();
        let ended = ended.iter().map(|(call, at)| (call.as_str(), *at));
        self.own::<WorkspaceScope>().window(window)?.new_views.next(chat.as_ref(), now, is_no_place, ended)
    }
}
