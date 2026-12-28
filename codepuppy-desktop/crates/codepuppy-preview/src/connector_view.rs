//! The views connectors have for the results of their tools: which one belongs to which call.

use codepuppy_contracts::entities::{McpAppViewId, SessionId};

/// What the view of `call` in the chat `session` is called. It names the call and nothing that ends, so it can be
/// opened again as long as the chat has the call. `None` for a name that is too long.
pub fn connector_view_of(session: &SessionId, call: &str) -> Option<McpAppViewId> {
    McpAppViewId::new(format!("{session}/{call}")).ok()
}

/// The chat and the call `view` belongs to.
pub fn call_of_view(view: &McpAppViewId) -> Option<(SessionId, &str)> {
    let (session, call) = view.as_str().split_once('/')?;
    Some((SessionId::new(session).ok()?, call))
}
