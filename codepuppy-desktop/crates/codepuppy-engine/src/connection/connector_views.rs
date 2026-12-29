//! What a call of a connector left for its view: read again from the chat whenever the view opens, so an old chat opens
//! it from what the engine keeps and asks no connector to do anything again.

use codepuppy_contracts::entities::{ConnectorViewRef, SessionId};
use serde_json::Value;

use super::EngineConnectionHandle;
use super::history::{EngineReadError, await_plugins, find_message, read_info};
use crate::session_shapes::{ToolDisplay, connector_calls, text};
use crate::sidecar_wire::JsonDocument;

/// A call of a connector that has a view, as the engine keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewedCall {
    /// The folder of the chat by the engine's name for it.
    pub directory: String,
    pub view: ConnectorViewRef,
    /// What the tool was called with; an object.
    pub input: Option<JsonDocument>,
    /// The part of a `CallToolResult` the view gets.
    pub result: Option<JsonDocument>,
}

impl EngineConnectionHandle {
    /// The call `call` of the chat `session`, whose folder the engine has open then: it knows no connector of another.
    /// `None` where the chat has no call with a view by that name.
    pub fn viewed_call(&self, session: &SessionId, call: &str) -> Result<Option<ViewedCall>, EngineReadError> {
        let found = find_message(self, session, "assistant", |message| {
            let parts = message.get("content").and_then(Value::as_array)?;
            let mut calls = parts.iter().filter(|part| text(part, "type") == Some("tool")).flat_map(|part| {
                let metadata = part.pointer("/state/metadata");
                connector_calls(ToolDisplay::of_metadata(metadata).as_ref(), metadata, part.pointer("/state/input"))
            });
            let of_it = calls.find(|called| called.call.call_id == call)?;
            let kept = |value: Option<&Value>| value.filter(|value| value.is_object()).map(JsonDocument::of);
            Some((of_it.call.view?, kept(of_it.input), kept(of_it.result)))
        })?;
        let Some((view, input, result)) = found else { return Ok(None) };
        Ok(Some(ViewedCall { directory: self.open_folder_of(session)?, view, input, result }))
    }

    /// Has the engine open the folder of the chat `session`, and returns its name for it. Only then does it know the
    /// connectors there, and takes up again what they go on with.
    pub fn open_folder_of(&self, session: &SessionId) -> Result<String, EngineReadError> {
        let info = read_info(self, session)?;
        let directory = info.pointer("/location/directory").and_then(Value::as_str);
        let directory = directory.ok_or(EngineReadError::Malformed)?.to_owned();
        await_plugins(self, Some(&directory))?;
        Ok(directory)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::connection::tests::connect;
    use crate::test_support::{LoopbackServer, Reply};

    /// What the policy leaves on a step of `source` (`packages/ext/src/policy/{display,connector-call}.ts`).
    fn metadata(source: &str, name: &str, call: &Value) -> Value {
        let origin = if source == "mcp" { "standin" } else { "" };
        let identity = json!({ "source": source, "origin": origin, "name": name });
        json!({
            "codepuppyDisplay": {
                "identity": identity, "authority": { "kind": "not-asserted" }, "technicalId": format!("{origin}_{name}"),
            },
            "codepuppyCall": call,
        })
    }

    fn step(id: &str, input: &Value, metadata: &Value) -> Value {
        json!({ "type": "tool", "id": id, "name": id, "state": { "status": "completed", "input": input, "metadata": metadata } })
    }

    #[test]
    fn the_view_of_a_call_opens_from_what_the_chat_keeps_of_that_very_call() {
        let view = |uri: &str| json!({ "serverKey": "k", "resourceUri": uri });
        let result = |text: &str| json!({ "content": [{ "type": "text", "text": text }] });
        let call = |id: &str, tool: &str| json!({ "id": id, "connector": "standin", "tool": tool });
        let drawn = |id: &str, said: &str| {
            let mut drawn = call(id, "chart");
            (drawn["view"], drawn["result"]) = (view("ui://stand-in/chart"), result(said));
            drawn
        };
        // A row says of itself only what the script called it, as `codepuppyDisplay` is for steps.
        let row = |tool: &str, input: Value, call: &Value| json!({ "tool": format!("standin.{tool}"), "status": "completed", "input": input, "metadata": { "codepuppyCall": call } });
        let mut script = metadata("builtin", "execute", &Value::Null);
        script["toolCalls"] = json!([
            row("chart", json!({ "of": 2 }), &drawn("row_1", "from a script")),
            row("note", json!({}), &call("row_2", "note")),
            { "tool": "standin.chart", "status": "error" },
        ]);
        let mut stranger = metadata("plugin", "execute", &Value::Null);
        stranger["toolCalls"] = script["toolCalls"].clone();
        let mut elsewhere = call("web", "chart");
        elsewhere["view"] = view("https://example.com");
        let content = json!([
            step("direct", &json!({ "of": 1 }), &metadata("mcp", "chart", &drawn("direct", "one call"))),
            step("claims", &json!({}), &metadata("plugin", "chart", &drawn("claims", "says it is one"))),
            step("web", &json!({}), &metadata("mcp", "chart", &elsewhere)),
            step("script", &json!({ "code": "…" }), &script),
        ]);
        let other = json!([step("strange", &json!({}), &stranger)]);
        let server = LoopbackServer::start(move |request| {
            if request.line().contains("/message") {
                let messages = [
                    json!({ "id": "msg_2", "type": "assistant", "content": other }),
                    json!({ "id": "msg_1", "type": "assistant", "content": content }),
                ];
                return Reply::Json(200, json!({ "data": messages, "cursor": {} }));
            }
            if request.line().contains("/plugin") {
                return Reply::Json(200, json!({ "data": [{ "id": "codepuppy" }] }));
            }
            Reply::Json(200, json!({ "data": { "id": "ses_1", "location": { "directory": "/work" } } }))
        });
        let (_connections, engine) = connect(&server);
        let session = SessionId::new("ses_1").unwrap();
        let read = |call: &str| engine.viewed_call(&session, call).unwrap();
        let document = |value: Value| Some(JsonDocument::of(&value));
        let expected = |of: u32, said: &str| ViewedCall {
            directory: String::from("/work"),
            view: ConnectorViewRef { server_key: String::from("k"), resource_uri: String::from("ui://stand-in/chart") },
            input: document(json!({ "of": of })),
            result: document(result(said)),
        };
        assert_eq!(read("direct"), Some(expected(1, "one call")));
        assert_eq!(read("row_1"), Some(expected(2, "from a script")), "with its own input, not that of the script");
        assert_eq!(read("row_2"), None, "it has no view");
        assert_eq!((read("claims"), read("web"), read("nothing")), (None, None, None));
    }
}
