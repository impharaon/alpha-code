//! Read-only views of a session: its whole history with what is queued and running, and the
//! approvals it waits for.
//!
//! The read order makes the history safe to merge: the place in the event stream is taken first,
//! then the inbox is read before the messages. A prompt delivered in between is found in both and
//! kept once, as a message; one that arrives later is on the live stream.

use codepuppy_contracts::entities::SessionId;
use codepuppy_session::HistorySnapshot;
use codepuppy_session::timeline::{HistoryExecution, HistoryMessage};
use serde_json::Value;

use super::EngineConnectionHandle;
use crate::client::wire::lock;
use crate::client::{EngineRequest, ExchangeFailure};
use crate::session_shapes::{project_history, queued_prompt, text};
use crate::sse::EngineApproval;

/// Messages read per request; the engine allows no more.
const PAGE: &str = "200";
/// Most pages read before the listing is taken for one that never ends.
const MAX_PAGES: usize = 5_000;

/// Why a read has no result. Reads have no effect and can be repeated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EngineReadError {
    #[error("the session does not exist")]
    SessionNotFound,
    #[error("the engine refused the read")]
    Refused,
    #[error("the engine gave no answer: {0}")]
    Unavailable(ExchangeFailure),
    #[error("the engine's answer was not understood")]
    Malformed,
}

/// Reads a JSON answer.
pub(crate) fn read(connection: &EngineConnectionHandle, request: &EngineRequest) -> Result<Value, EngineReadError> {
    let answer = connection.send(request).map_err(EngineReadError::Unavailable)?;
    if answer.status == 404 && answer.error_tag().as_deref() == Some("SessionNotFoundError") {
        return Err(EngineReadError::SessionNotFound);
    }
    if !answer.is_success() {
        return Err(EngineReadError::Refused);
    }
    answer.json().ok_or(EngineReadError::Malformed)
}

/// Reads the `data` list of an answer.
fn read_list(connection: &EngineConnectionHandle, request: &EngineRequest) -> Result<Vec<Value>, EngineReadError> {
    match read(connection, request)?.get_mut("data").map(Value::take) {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(EngineReadError::Malformed),
    }
}

/// One page of messages, newest first, and the cursor of the next older page.
pub(crate) fn read_messages(
    connection: &EngineConnectionHandle,
    session: &SessionId,
    limit: &str,
    cursor: Option<&str>,
) -> Result<(Vec<Value>, Option<String>), EngineReadError> {
    let request = EngineRequest::get(&["api", "session", session.as_str(), "message"]).query("limit", limit);
    // The cursor carries the order it was made with.
    let request = match cursor {
        Some(cursor) => request.query("cursor", cursor),
        None => request.query("order", "desc"),
    };
    let mut page = read(connection, &request)?;
    let next = page.get("cursor").and_then(|cursor| text(cursor, "next")).map(str::to_owned);
    match page.get_mut("data").map(Value::take) {
        Some(Value::Array(messages)) => Ok((messages, next)),
        _ => Err(EngineReadError::Malformed),
    }
}

pub(crate) fn read_inbox(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<Vec<Value>, EngineReadError> {
    read_list(connection, &EngineRequest::get(&["api", "session", session.as_str(), "inbox"]))
}

/// Whether the engine runs a turn of the session.
pub(crate) fn read_active(connection: &EngineConnectionHandle, session: &SessionId) -> Result<bool, EngineReadError> {
    let active = read(connection, &EngineRequest::get(&["api", "session", "active"]))?;
    let sessions = active.get("data").and_then(Value::as_object).ok_or(EngineReadError::Malformed)?;
    Ok(sessions.contains_key(session.as_str()))
}

/// Whether work the session or one of its subagents moved to the background still runs. Its end wakes
/// the session again, so the session is not done before that (`experimental.job.list`).
pub(crate) fn read_background(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<bool, EngineReadError> {
    let request = EngineRequest::get(&["api", "experimental", "job"])
        .query("sessionID", session.as_str())
        .query("status", "running")
        .query("descendants", "true");
    Ok(!read_list(connection, &request)?.is_empty())
}

fn read_all_messages(connection: &EngineConnectionHandle, session: &SessionId) -> Result<Vec<Value>, EngineReadError> {
    let mut messages = Vec::new();
    let mut cursor = None;
    for _ in 0..MAX_PAGES {
        let (page, next) = read_messages(connection, session, PAGE, cursor.as_deref())?;
        messages.extend(page);
        cursor = next;
        if cursor.is_none() {
            messages.reverse();
            return Ok(messages);
        }
    }
    Err(EngineReadError::Malformed)
}

pub(super) fn fetch(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<HistorySnapshot, EngineReadError> {
    let seq = lock(connection.projector()).seq();
    let running = read_active(connection, session)?;
    let inbox = read_inbox(connection, session)?;
    let stored = read_all_messages(connection, session)?;

    let mut projector = lock(connection.projector());
    let (messages, turns) = project_history(&stored, projector.displays());
    let turn_id = turns.current().cloned();
    projector.adopt_history(session, &inbox, running.then_some(turns));
    drop(projector);
    let delivered = |id: &str| messages.iter().any(|message: &HistoryMessage| message.id.as_str() == id);
    let inbox = inbox
        .iter()
        .filter_map(|item| queued_prompt(text(item, "id")?, item))
        .filter(|item| !delivered(item.id.as_str()))
        .collect();
    let execution = if running { HistoryExecution::Running { turn_id } } else { HistoryExecution::Idle };
    Ok(HistorySnapshot { generation: connection.generation(), seq, messages, execution, inbox })
}

pub(super) fn fetch_approvals(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<Vec<EngineApproval>, EngineReadError> {
    let requests = read_list(connection, &EngineRequest::get(&["api", "session", session.as_str(), "permission"]))?;
    if requests.is_empty() {
        return Ok(Vec::new());
    }
    let info = read(connection, &EngineRequest::get(&["api", "session", session.as_str()]))?;
    let directory =
        info.get("data").and_then(|session| session.get("location")).and_then(|location| text(location, "directory"));
    let mut projector = lock(connection.projector());
    Ok(requests.iter().filter_map(|request| projector.adopt_approval(request, directory)).collect())
}
