//! What the connectors do beside the calls of the assistant: the tasks they go on with. Whoever asks the engine for
//! them is outside; here is what the windows show of them and what the user does with them.

use codepuppy_contracts::entities::{ConnectorCallRef, McpAppViewId, PreviewResourceRef};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_engine::connector_runtime::{ConnectorNews, ConnectorTask};
use codepuppy_preview::{ConnectorView, NativeBounds, Picture, ViewStage, call_of_view, connector_view_of, view_in};
use codepuppy_session::timeline::{PartContent, Span};
use codepuppy_session::tool_display::CallFacts;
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
    /// What is known of the tasks of `chat`. The engine that runs is asked for them once.
    fn tasks_of(&self, chat: &SessionId) -> Vec<ConnectorTask>;
    /// The icon of `tool` of `connector` in `chat`, whose folder that is, for a dark window or a light one. The connector
    /// is asked for its icons once.
    fn icon(&self, folder: &CanonicalDirectory, connector: &str, tool: &str, is_dark: bool) -> Option<Picture>;
    /// Has the connector end the task `id`.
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

/// A view a window is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownView {
    pub view: McpAppViewId,
    /// The window is a dark one.
    pub is_dark: bool,
    /// The room there is for it, once it was drawn.
    pub room: Option<NativeBounds>,
}

/// Whether the window is a dark one.
fn is_dark(state: &WindowState) -> bool {
    state.presented.as_ref().is_some_and(|drawn| drawn.theme.mode == ColorMode::Dark)
}

/// The calls of connectors with a view in `chat`, in order, each with when its step began and ended.
fn viewed_calls<'a>(
    session: &'a codepuppy_session::Snapshot,
    chat: &SessionId,
) -> impl Iterator<Item = (&'a ConnectorCallRef, Span)> {
    let messages = session.timelines.get(chat).into_iter().flat_map(|timeline| timeline.messages());
    let steps = messages.flat_map(|message| &message.parts).filter_map(|part| match &part.content {
        PartContent::ToolCall(step) => Some(&step.display.facts),
        _ => None,
    });
    let of_step = |facts: &'a CallFacts| {
        facts.connector_calls.iter().flat_map(|calls| calls.iter()).map(|call| (call, facts.time))
    };
    steps.flat_map(of_step).filter(|(call, _)| call.view.is_some())
}

/// Whether the chat `view` belongs to has its call.
pub(super) fn has_view(session: &codepuppy_session::Snapshot, view: &McpAppViewId) -> bool {
    let Some((chat, call)) = call_of_view(view) else { return false };
    viewed_calls(session, &chat).any(|(viewed, _)| viewed.call_id == call)
}

impl HostCore {
    /// The user ends the task `id` of the chat in `window`.
    pub(super) fn end_connector_task(&mut self, window: WindowId, id: &str) -> Result<(), HostError> {
        if let Some(apps) = self.workspace.connector_apps() {
            apps.end_task(id);
            self.windows.redraw(window);
        }
        Ok(())
    }

    /// Has every window that is on the view of a connector have it, and every other view ended. A view belongs to its
    /// chat: a window that left that has it no more. One of a call that just ended opens beside its chat by itself.
    pub(super) fn follow_connector_views(&mut self) {
        let Some(apps) = self.workspace.connector_apps().cloned() else { return };
        let now = self.kernel.clock.now_utc();
        let mut shown = Vec::new();
        for window in self.windows.ids() {
            if let Some(view) = self.new_connector_view(window, now) {
                self.show_preview(window, PreviewResourceRef::McpAppView { view_id: view }).ok();
                self.switch_surface(window, Surface::Workspace);
                self.windows.redraw(window);
            }
            let Some((view, room)) = self.connector_view_in(window) else { continue };
            let Some(state) = self.windows.get(&window) else { continue };
            let chat = state.chat.as_ref().and_then(|chat| chat.session.clone());
            if call_of_view(&view).map(|(chat, _)| chat) != chat {
                self.close_preview(window).ok();
                self.windows.redraw(window);
                continue;
            }
            shown.push(ShownView { view, is_dark: is_dark(state), room });
        }
        apps.show_views(&shown);
        self.only_open_views_ask(|of| {
            let is_it = |shown: &&ShownView| call_of_view(&shown.view) == call_of_view(of);
            let state = shown.iter().find(is_it).and_then(|shown| apps.view(&shown.view));
            state.is_some_and(|state| state.stage() == ViewStage::Open)
        });
    }

    /// Another account is signed in: no window is on the view of a connector any more. The chat keeps what its button
    /// opens it from again.
    pub(super) fn close_connector_views(&mut self) {
        for window in self.windows.ids() {
            let pane = self.workspace.pane(window);
            let shown = pane.as_ref().and_then(|pane| pane.current()).map(|entry| &entry.resource);
            if matches!(shown, Some(PreviewResourceRef::McpAppView { .. })) {
                self.close_preview(window).ok();
                self.windows.redraw(window);
            }
        }
    }

    /// The view that opens by itself in `window` at `now`. None does while the window is on another page or a file is
    /// edited where it would go: it is due once that is over.
    fn new_connector_view(&mut self, window: WindowId, now: UtcTimestamp) -> Option<McpAppViewId> {
        let state = self.windows.get(&window)?;
        let chat = state.chat.as_ref().and_then(|chat| chat.session.clone());
        let is_seen = state.shows(Surface::Conversation) && !self.is_edited_beside(window);
        self.with_new_views(window, |new| new.is_on(chat.as_ref(), now));
        let chat = chat.filter(|_| is_seen)?;
        let viewed = viewed_calls(self.conversation.snapshot(), &chat);
        let ended: Vec<(String, UtcTimestamp)> =
            viewed.filter_map(|(call, time)| Some((call.call_id.clone(), time.ended?))).collect();
        let ended = ended.iter().map(|(call, at)| (call.as_str(), *at));
        let due = self.with_new_views(window, |new| new.due(ended).map(str::to_owned))??;
        connector_view_of(&chat, &due)
    }

    /// How far the view of a connector is that `window` is on.
    pub(super) fn connector_view(&self, window: WindowId) -> Option<ConnectorView> {
        let (view, _) = self.connector_view_in(window)?;
        // What nobody asked for yet opens with the next look.
        Some(self.workspace.connector_apps()?.view(&view).unwrap_or_default())
    }

    /// The user knows that the view in `window` was kept from an address.
    pub(super) fn know_view_blocked(&self, window: WindowId) {
        if let (Some(apps), Some((view, _))) = (self.workspace.connector_apps(), self.connector_view_in(window)) {
            apps.is_known_to_be_blocked(&view);
        }
    }

    /// What `window` opens for `resource`: every window has a view of a connector of its own, and one that is gone is
    /// asked for again.
    pub(super) fn own_view(&mut self, window: WindowId, resource: PreviewResourceRef) -> PreviewResourceRef {
        let PreviewResourceRef::McpAppView { view_id } = &resource else { return resource };
        let Some(view_id) = view_in(window, view_id) else { return resource };
        if let Some((_, call)) = call_of_view(&view_id) {
            self.with_new_views(window, |new| new.is_opened(call));
        }
        if let Some(apps) = self.workspace.connector_apps() {
            apps.open_again(&view_id);
        }
        PreviewResourceRef::McpAppView { view_id }
    }

    /// The tasks connectors go on with in `chat`.
    pub(super) fn connector_tasks(&self, chat: &SessionId) -> Vec<ConnectorTask> {
        self.workspace.connector_apps().map(|apps| apps.tasks_of(chat)).unwrap_or_default()
    }

    /// The icon of `tool` of `connector` for the chat in `window`.
    pub(super) fn connector_icon(&self, window: WindowId, connector: &str, tool: &str) -> Option<Picture> {
        let state = self.windows.get(&window)?;
        let folder = &state.chat.as_ref()?.directory;
        self.workspace.connector_apps()?.icon(folder, connector, tool, is_dark(state))
    }

    /// Takes in what happened at the connectors. Returns whether anything did.
    pub(super) fn follow_connector_apps(&mut self) -> bool {
        self.workspace.connector_apps().is_some_and(|apps| apps.take_news())
    }
}
