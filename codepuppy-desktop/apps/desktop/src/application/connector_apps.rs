//! What the connectors do beside the calls of the assistant: the tasks they go on with. Whoever asks the engine for
//! them is outside; here is what the windows show of them and what the user does with them.

use codepuppy_engine::connector_runtime::{ConnectorNews, ConnectorTask};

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
    /// Has the connector end the task `id`.
    fn end_task(&self, id: &str);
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

    /// The tasks connectors go on with in `chat`.
    pub(super) fn connector_tasks(&self, chat: &SessionId) -> Vec<ConnectorTask> {
        self.workspace.connector_apps().map(|apps| apps.tasks_of(chat)).unwrap_or_default()
    }

    /// Takes in what happened at the connectors. Returns whether anything did.
    pub(super) fn follow_connector_apps(&mut self) -> bool {
        self.workspace.connector_apps().is_some_and(|apps| apps.take_news())
    }
}
