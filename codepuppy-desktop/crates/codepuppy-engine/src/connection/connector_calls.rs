//! The calls of the tools of connectors in the conversations of a project, the newest first
//! (`packages/ui-mac/src/renderer/extensions/connector-calls.ts`).
//!
//! The engine keeps them with its messages and nobody writes them down a second time. Which connector a call
//! was for is in the snapshot the tool policy left on it, never guessed from what the tool is called.
//!
//! A model calls the tools of connectors from a program it writes, unless a connector says otherwise
//! (`packages/core/src/tool/mcp.ts`). Those are the calls of the program, which the released client does not count.

use std::collections::{BTreeSet, VecDeque};

use codepuppy_contracts::entities::{CanonicalDirectory, SessionId, ToolOrigin};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_extensions::call_log::{CallEnd, CallReader, ConnectorCall};
use serde::Deserialize;
use serde_json::Value;

use super::EngineConnectionHandle;
use super::history::{EngineReadError, read, read_messages_of};
use crate::client::EngineRequest;
use crate::session_shapes::{ToolDisplay, ToolIdentity, text};

/// Entries read per request; the engine allows no more.
const PAGE: &str = "200";

/// A conversation whose messages are being read.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Open {
    session: SessionId,
    cursor: Option<String>,
    /// When the oldest message that was read came.
    oldest: i64,
}

/// Reads the calls of some connectors as far back as it is asked to, and goes on from there the next time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorCalls {
    /// The project whose conversations count; `None` for all of them.
    directory: Option<CanonicalDirectory>,
    connectors: BTreeSet<String>,
    found: Vec<ConnectorCall>,
    /// The conversations that were listed and not read yet, with when each last changed.
    waiting: VecDeque<(SessionId, i64)>,
    open: Option<Open>,
    listed_to: Option<String>,
    /// When the last conversation that was listed changed; nothing is left to list below it once it is `MIN`.
    last: i64,
}

/// A part of a message that calls a tool.
#[derive(Deserialize)]
struct ToolPart {
    state: Value,
    time: Value,
}

/// The tool that runs a program of the model.
const PROGRAM: &str = "execute";

/// Which connector of `connectors` was called and with which tool, by the snapshot on the call.
fn called(display: ToolDisplay, connectors: &BTreeSet<String>) -> Option<(String, String)> {
    let ToolIdentity { source, origin, name } = display.identity;
    (source == ToolOrigin::Mcp && connectors.contains(&origin)).then_some((origin, name))
}

/// The same of a call a program made. Nothing but the path the program called it by is on one that failed: the name
/// space of the connector and the tool (`qualifiedName` of `packages/core/src/codemode/tool.ts`).
fn called_inside(call: &Value, connectors: &BTreeSet<String>) -> Option<(String, String)> {
    if let Some(display) = ToolDisplay::of_metadata(call.get("metadata")) {
        return called(display, connectors);
    }
    let (space, tool) = text(call, "tool")?.split_once('.')?;
    let connector = connectors.iter().find(|connector| name_space(connector) == space)?;
    Some((connector.clone(), tool.to_owned()))
}

/// What the tools of `connector` are under in a program (`normalizedName` of `packages/core/src/tool/runtime.ts`).
fn name_space(connector: &str) -> String {
    let plain = |letter: &char| letter.is_ascii_alphanumeric() || matches!(letter, '_' | '-');
    connector.encode_utf16().map(|unit| char::from_u32(unit.into()).filter(plain).unwrap_or('_')).collect()
}

/// The calls of `connectors` in `part` of a message, the last first: the one it is, or those of the program it ran.
/// Of the latter the engine keeps how each went, not when and for how long (`ExecuteCall` of the same file).
fn calls_of(part: &Value, connectors: &BTreeSet<String>) -> Vec<ConnectorCall> {
    let is_call = text(part, "type") == Some("tool");
    let read = || {
        let ToolPart { state, time } = is_call.then(|| ToolPart::deserialize(part).ok()).flatten()?;
        let at = |field: &str| time.get(field).and_then(Value::as_i64);
        let began = at("ran").or_else(|| at("created"))?;
        let took = at("completed").map(|ended| u64::try_from(ended - began).unwrap_or_default());
        Some((state, UtcTimestamp::from_epoch_millis(began), took))
    };
    let Some((state, at, took)) = read() else { return Vec::new() };
    let call = |(connector, tool), end| ConnectorCall { connector, tool, at, end };
    let metadata = state.get("metadata");
    let end = match text(&state, "status") {
        Some("completed") => CallEnd::Done(took),
        Some("error") => CallEnd::Failed(took),
        _ => CallEnd::Running,
    };
    if text(part, "name") != Some(PROGRAM) {
        let called = ToolDisplay::of_metadata(metadata).and_then(|display| called(display, connectors));
        return called.map(|called| call(called, end)).into_iter().collect();
    }
    let inside = metadata.and_then(|metadata| metadata.get("toolCalls")).and_then(Value::as_array);
    let inside = inside.into_iter().flatten().rev().filter_map(|inner| {
        let end = match text(inner, "status") {
            Some("completed") => CallEnd::Done(None),
            Some("running") if end == CallEnd::Running => CallEnd::Running,
            _ => CallEnd::Failed(None),
        };
        Some(call(called_inside(inner, connectors)?, end))
    });
    inside.collect()
}

impl CallReader for ConnectorCalls {
    fn calls(&self) -> &[ConnectorCall] {
        let open = self.open.as_ref().map(|open| open.oldest);
        let waiting = self.waiting.front().map(|(_, changed)| *changed);
        let edge = [open, waiting, Some(self.last)].into_iter().flatten().max().unwrap_or(i64::MIN);
        let is_settled = |call: &&ConnectorCall| self.is_complete() || call.at.epoch_millis() > edge;
        &self.found[..self.found.iter().take_while(is_settled).count()]
    }

    /// Whether every conversation was read.
    fn is_complete(&self) -> bool {
        self.last == i64::MIN && self.waiting.is_empty() && self.open.is_none()
    }
}

impl ConnectorCalls {
    /// Of `connectors`, as the engine calls them, in the conversations of `directory`. A connector of the same
    /// name may be another service in another project.
    pub fn new(directory: Option<CanonicalDirectory>, connectors: BTreeSet<String>) -> Self {
        let (found, waiting) = (Vec::new(), VecDeque::new());
        Self { directory, connectors, found, waiting, open: None, listed_to: None, last: i64::MAX }
    }

    /// Reads on until there are `newest` of them, or all, or nobody is `wanted` any more. What was read stays
    /// when one read fails.
    pub fn read(
        &mut self,
        engine: &EngineConnectionHandle,
        newest: usize,
        mut wanted: impl FnMut() -> bool,
    ) -> Result<(), EngineReadError> {
        while !self.is_complete() && self.calls().len() < newest && wanted() {
            self.step(engine)?;
        }
        Ok(())
    }

    fn step(&mut self, engine: &EngineConnectionHandle) -> Result<(), EngineReadError> {
        if self.open.is_none() {
            let next = self.waiting.pop_front();
            self.open = next.map(|(session, changed)| Open { session, cursor: None, oldest: changed });
        }
        let Some(open) = &mut self.open else { return self.list(engine) };
        let read = read_messages_of(engine, &open.session, "assistant", PAGE, open.cursor.as_deref());
        let (messages, next) = match read {
            // It was deleted since it was listed.
            Err(EngineReadError::SessionNotFound) => (Vec::new(), None),
            read => read?,
        };
        for message in &messages {
            let parts = message.get("content").and_then(Value::as_array).into_iter().flatten();
            self.found.extend(parts.flat_map(|part| calls_of(part, &self.connectors)));
            let created = message.pointer("/time/created").and_then(Value::as_i64);
            open.oldest = open.oldest.min(created.unwrap_or(i64::MAX));
        }
        self.found.sort_by_key(|call| std::cmp::Reverse(call.at));
        match next {
            Some(next) if !messages.is_empty() => open.cursor = Some(next),
            _ => self.open = None,
        }
        Ok(())
    }

    /// Lists the next conversations, those that changed last first.
    fn list(&mut self, engine: &EngineConnectionHandle) -> Result<(), EngineReadError> {
        let request = EngineRequest::get(&["api", "session"]).query("limit", PAGE);
        // The cursor carries the folder and the order it was made with.
        let request = match (&self.listed_to, &self.directory) {
            (Some(cursor), _) => request.query("cursor", cursor),
            (None, None) => request.query("order", "desc"),
            (None, Some(directory)) => {
                let folder = engine.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
                request.query("order", "desc").query("directory", &folder)
            }
        };
        let page = read(engine, &request)?;
        let listed = page.get("data").and_then(Value::as_array).ok_or(EngineReadError::Malformed)?;
        for info in listed {
            let Some(session) = text(info, "id").and_then(|id| SessionId::new(id).ok()) else { continue };
            let changed = info.pointer("/time/updated").and_then(Value::as_i64).unwrap_or_default();
            self.last = self.last.min(changed);
            self.waiting.push_back((session, changed));
        }
        self.listed_to = page.get("cursor").and_then(|cursor| text(cursor, "next")).map(str::to_owned);
        if self.listed_to.is_none() || listed.is_empty() {
            self.last = i64::MIN;
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::connection::tests::connect;
    use crate::test_support::{LoopbackServer, Reply};

    /// What the tool policy leaves on a call.
    fn display(source: &str, origin: &str, name: &str) -> Value {
        let identity = json!({ "source": source, "origin": origin, "name": name });
        json!({
            "identity": identity, "authority": { "kind": "not-asserted" }, "technicalId": format!("{origin}_{name}"),
        })
    }

    /// A call as the engine stores it (`packages/ui-mac/src/renderer/extensions/connector-calls.test.ts`).
    fn call(origin: &str, name: &str, ran: i64, state: &str) -> Value {
        json!({
            "type": "tool", "id": format!("call-{ran}"), "name": name,
            "state": { "status": state, "metadata": { "codepuppyDisplay": display("mcp", origin, name) } },
            "time": { "created": ran - 5, "ran": ran, "completed": ran + 1_200 },
        })
    }

    fn message(created: i64, parts: &[Value]) -> Value {
        json!({ "type": "assistant", "id": format!("msg_{created}"), "time": { "created": created }, "content": parts })
    }

    fn engine() -> LoopbackServer {
        LoopbackServer::start(|request| {
            let session = |id: &str, updated: i64| json!({ "id": id, "time": { "updated": updated } });
            let page =
                |data: Value, next: Option<&str>| Reply::Json(200, json!({ "data": data, "cursor": { "next": next } }));
            match request.target.split('?').next().unwrap() {
                "/api/session" if request.target.contains("cursor=older") => page(json!([session("ses_3", 100)]), None),
                "/api/session" => page(json!([session("ses_1", 900), session("ses_2", 500)]), Some("older")),
                "/api/session/ses_1/message" if request.target.contains("cursor=back") => {
                    page(json!([message(300, &[call("notes", "search", 310, "error")])]), None)
                }
                "/api/session/ses_1/message" => {
                    let parts = [
                        call("notes", "read", 850, "completed"),
                        call("other", "read", 860, "completed"),
                        json!({ "type": "tool", "id": "x", "state": { "status": "completed" }, "time": { "created": 870 } }),
                    ];
                    page(json!([message(800, &parts)]), Some("back"))
                }
                "/api/session/ses_2/message" => {
                    page(json!([message(400, &[call("notes", "read", 450, "streaming")])]), None)
                }
                "/api/session/ses_3/message" => {
                    page(json!([message(90, &[call("notes", "read", 95, "completed")])]), None)
                }
                other => panic!("{other}"),
            }
        })
    }

    fn told(calls: &ConnectorCalls) -> Vec<(i64, &str, CallEnd)> {
        calls.calls().iter().map(|call| (call.at.epoch_millis(), call.tool.as_str(), call.end)).collect()
    }

    #[test]
    fn the_calls_of_a_connector_are_read_newest_first_and_only_as_far_back_as_asked() {
        let server = engine();
        let (_connections, engine) = connect(&server);
        let mut calls = ConnectorCalls::new(None, BTreeSet::from([String::from("notes")]));
        calls.read(&engine, 1, || true).unwrap();
        assert_eq!(told(&calls), [(850, "read", CallEnd::Done(Some(1_200)))]);
        assert!(!calls.is_complete());
        let before = server.lines().len();
        calls.read(&engine, 1, || true).unwrap();
        assert_eq!(server.lines().len(), before, "it has that many already");

        // A call of a conversation that was not read yet never comes in front of one that is shown.
        calls.read(&engine, usize::MAX, || true).unwrap();
        let (done, failed) = (CallEnd::Done(Some(1_200)), CallEnd::Failed(Some(1_200)));
        let all = [(850, "read", done), (450, "read", CallEnd::Running), (310, "search", failed), (95, "read", done)];
        assert_eq!((told(&calls).as_slice(), calls.is_complete()), (&all[..], true));
    }

    /// A program that ran, or runs, with the calls it made (`ExecuteCall` of `packages/core/src/codemode/tool.ts`).
    fn program(state: &str, calls: &Value) -> Value {
        json!({
            "type": "tool", "id": "call-program", "name": "execute",
            "state": { "status": state, "metadata": { "toolCalls": calls } },
            "time": { "created": 995, "ran": 1_000, "completed": 9_000 },
        })
    }

    #[test]
    fn a_call_a_program_made_is_one_of_the_connector_and_says_how_it_went_by_itself() {
        let connectors = BTreeSet::from(["notes", "my docs"].map(String::from));
        let calls = json!([
            { "tool": "notes.read", "status": "completed", "metadata": { "codepuppyDisplay": display("mcp", "notes", "read") } },
            { "tool": "other.read", "status": "completed", "metadata": { "codepuppyDisplay": display("mcp", "other", "read") } },
            { "tool": "notes.read", "status": "completed", "metadata": { "codepuppyDisplay": display("builtin", "engine", "read") } },
            { "tool": "read", "status": "completed" },
            { "tool": "my_docs.find", "status": "error", "input": { "for": "notes.read" } },
            { "tool": "my docs.seek", "status": "error" },
            { "tool": "notes.write", "status": "interrupted" },
            { "tool": "notes.search", "status": "running" },
        ]);
        let told = |state: &str| -> Vec<(String, String, CallEnd)> {
            let calls = calls_of(&program(state, &calls), &connectors);
            assert!(calls.iter().all(|call| call.at.epoch_millis() == 1_000), "when the program ran: {calls:?}");
            calls.into_iter().map(|call| (call.connector, call.tool, call.end)).collect()
        };
        let all = |last: CallEnd| {
            [("notes", "search", last), ("notes", "write", CallEnd::Failed(None))]
                .into_iter()
                .chain([("my docs", "find", CallEnd::Failed(None)), ("notes", "read", CallEnd::Done(None))])
                .map(|(connector, tool, end)| (connector.to_owned(), tool.to_owned(), end))
                .collect::<Vec<_>>()
        };
        // The last first. One that was on its way as the program ended did not come to an end.
        assert_eq!(told("running"), all(CallEnd::Running));
        assert_eq!(told("completed"), all(CallEnd::Failed(None)));
        assert_eq!(told("error"), all(CallEnd::Failed(None)));
        assert_eq!(calls_of(&program("completed", &Value::Null), &connectors), [], "a program that called nobody");
    }

    #[test]
    fn nobody_waits_for_calls_that_are_not_wanted_any_more() {
        let server = engine();
        let (_connections, engine) = connect(&server);
        let mut calls = ConnectorCalls::new(None, BTreeSet::from([String::from("notes")]));
        calls.read(&engine, usize::MAX, || false).unwrap();
        assert_eq!((server.lines().len(), calls.is_complete()), (0, false));
    }
}
