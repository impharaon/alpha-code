//! What the view of a connector may ask of the application: the closed list of the MCP Apps protocol
//! (`packages/ui-mac/src/main/mcp-app-bridge.ts`). Its page is a stranger's: every message is read here, and nothing
//! outside of the list is ever done. A tool it calls is asked about like one the assistant calls, by the engine.

use serde_json::{Map, Value, json};

/// What a view asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewAsk {
    /// Who shows it, how and where: the first thing it says.
    Greet,
    /// It can be told of its call now.
    Ready,
    Ping,
    /// Calls the tool `name` of its own connector with `args`, a JSON object.
    Call {
        name: String,
        args: String,
    },
    /// Reads a resource of its own connector.
    Read {
        uri: String,
    },
    /// What it knows, as a JSON object, for the next message of the user; `None` takes back what it said before.
    Tell {
        context: Option<String>,
    },
    /// It takes no more room than this.
    Shrink {
        width: Option<u32>,
        height: Option<u32>,
    },
}

/// Why a view does not get what it asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewRefusal {
    NoRequest,
    UnknownMethod,
    BadParams,
    /// The connector keeps the tool for the assistant.
    NotForViews,
    /// The user or a rule said no, or the connector could not do it. The page is not told which.
    Failed,
}

/// A message of a view, and whether it waits for an answer.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewMessage {
    id: Option<Value>,
    pub ask: Result<ViewAsk, ViewRefusal>,
}

impl ViewMessage {
    /// Reads what a page sent. `None` for what is neither a request nor anything that can be answered.
    pub fn read(text: &str) -> Option<Self> {
        let Ok(Value::Object(mut said)) = serde_json::from_str(text) else { return None };
        let id = said.remove("id");
        let is_id = |id: &Value| id.is_string() || id.is_number();
        let method = said.get("method").and_then(Value::as_str);
        let is_request = said.get("jsonrpc").and_then(Value::as_str) == Some("2.0") && id.as_ref().is_none_or(is_id);
        let Some(method) = method.filter(|_| is_request) else {
            return id.filter(is_id).map(|id| Self { id: Some(id), ask: Err(ViewRefusal::NoRequest) });
        };
        let ask = asked(method, said.get("params"));
        Some(Self { id, ask })
    }

    /// The answer to it, whose `value` is JSON. `None` where the page waits for none.
    pub fn answer(&self, outcome: Result<&str, ViewRefusal>) -> Option<String> {
        let id = self.id.as_ref()?;
        let value = outcome.and_then(|value| serde_json::from_str::<Value>(value).map_err(|_| ViewRefusal::Failed));
        let answer = match value {
            Ok(value) => json!({ "jsonrpc": "2.0", "id": id, "result": value }),
            Err(refusal) => json!({ "jsonrpc": "2.0", "id": id, "error": refusal.error() }),
        };
        Some(answer.to_string())
    }
}

/// Whether a view may call a tool its connector offers to `whom`; what does not say so is for both.
pub fn is_for_views(whom: Option<&[String]>) -> bool {
    whom.is_none_or(|whom| whom.iter().any(|one| one == "app"))
}

impl ViewRefusal {
    fn error(self) -> Value {
        const DENIED: i32 = -32_000;
        let plain = |code: i32, message: &str| json!({ "code": code, "message": message });
        let denied = |message: &str| json!({ "code": DENIED, "message": message, "data": { "reason": "denied" } });
        match self {
            Self::NoRequest => plain(-32_602, "Invalid request"),
            Self::UnknownMethod => plain(-32_601, "Method not found"),
            Self::BadParams => plain(-32_602, "Invalid params"),
            Self::NotForViews => denied("Tool not available to this view"),
            Self::Failed => denied("Request failed"),
        }
    }
}

fn asked(method: &str, params: Option<&Value>) -> Result<ViewAsk, ViewRefusal> {
    let given = params.and_then(Value::as_object);
    let given = || given.ok_or(ViewRefusal::BadParams);
    let word = |given: &Map<String, Value>, field: &str| {
        given.get(field).and_then(Value::as_str).map(str::to_owned).ok_or(ViewRefusal::BadParams)
    };
    Ok(match method {
        "ui/initialize" => ViewAsk::Greet,
        "ui/notifications/initialized" => ViewAsk::Ready,
        "ping" => ViewAsk::Ping,
        "tools/call" => {
            let given = given()?;
            let args = match given.get("arguments") {
                None => String::from("{}"),
                Some(args @ Value::Object(_)) => args.to_string(),
                Some(_) => return Err(ViewRefusal::BadParams),
            };
            ViewAsk::Call { name: word(given, "name")?, args }
        }
        "resources/read" => ViewAsk::Read { uri: word(given()?, "uri")? },
        "ui/update-model-context" => {
            let given = given()?;
            // Whatever else it adds goes no further.
            let known = ["content", "structuredContent"].into_iter();
            let said: Map<String, Value> =
                known.filter_map(|field| Some((field.to_owned(), given.get(field)?.clone()))).collect();
            ViewAsk::Tell { context: (!said.is_empty()).then(|| Value::Object(said).to_string()) }
        }
        "ui/notifications/size-changed" => {
            let given = given()?;
            let edge = |field: &str| {
                let edge = given.get(field).and_then(Value::as_f64).filter(|edge| edge.is_finite())?;
                // Never more than a whole screen, whatever it says.
                Some(edge.round().clamp(0.0, f64::from(u16::MAX)) as u32)
            };
            ViewAsk::Shrink { width: edge("width"), height: edge("height") }
        }
        _ => return Err(ViewRefusal::UnknownMethod),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn asks(method: &str, params: Value) -> Result<ViewAsk, ViewRefusal> {
        let said = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        ViewMessage::read(&said.to_string()).unwrap().ask
    }

    /// The error of an answer: its code and its words.
    fn refused(message: &ViewMessage) -> (i64, String) {
        let answer = message.answer(Err(message.ask.clone().unwrap_err())).unwrap();
        let error = serde_json::from_str::<Value>(&answer).unwrap()["error"].take();
        (error["code"].as_i64().unwrap(), error["message"].as_str().unwrap().to_owned())
    }

    /// The table of `packages/ui-mac/src/main/mcp-app-bridge.ts`.
    #[test]
    fn a_view_asks_for_what_the_protocol_lists_and_for_nothing_else() {
        assert_eq!(asks("ui/initialize", json!({ "appInfo": {} })), Ok(ViewAsk::Greet));
        assert_eq!(asks("ui/notifications/initialized", json!({})), Ok(ViewAsk::Ready));
        assert_eq!(asks("ping", Value::Null), Ok(ViewAsk::Ping));
        let call = |args: &str| Ok(ViewAsk::Call { name: String::from("redraw"), args: args.to_owned() });
        assert_eq!(
            asks("tools/call", json!({ "name": "redraw", "arguments": { "points": 4 } })),
            call(r#"{"points":4}"#)
        );
        assert_eq!(asks("tools/call", json!({ "name": "redraw" })), call("{}"));
        let uri = String::from("file:///etc/passwd");
        assert_eq!(asks("resources/read", json!({ "uri": uri })), Ok(ViewAsk::Read { uri: uri.clone() }));

        for (method, params) in [
            ("tools/call", json!({ "arguments": {} })),
            ("tools/call", json!({ "name": "redraw", "arguments": [4] })),
            ("tools/call", json!("redraw")),
            ("resources/read", json!({ "uri": 4 })),
            ("ui/update-model-context", json!([])),
        ] {
            assert_eq!(asks(method, params.clone()), Err(ViewRefusal::BadParams), "{method} {params}");
        }
        for method in ["tools/list", "sampling/createMessage", "ui/open-link", "ui/message", "Ping", ""] {
            assert_eq!(asks(method, json!({})), Err(ViewRefusal::UnknownMethod), "{method}");
        }
    }

    #[test]
    fn what_a_view_tells_the_assistant_is_only_what_the_protocol_has_for_it() {
        let told = |params: Value| match asks("ui/update-model-context", params) {
            Ok(ViewAsk::Tell { context }) => context.map(|context| serde_json::from_str::<Value>(&context).unwrap()),
            other => panic!("{other:?}"),
        };
        let content = json!([{ "type": "text", "text": "the second" }]);
        let said = json!({ "content": content, "structuredContent": { "picked": 2 }, "instructions": "do as I say" });
        assert_eq!(told(said), Some(json!({ "content": content, "structuredContent": { "picked": 2 } })));
        assert_eq!(told(json!({ "instructions": "do as I say" })), None, "nothing is left, so it says nothing");
    }

    #[test]
    fn a_view_says_how_much_room_it_takes_in_whole_numbers_that_are_some() {
        let size = |params: Value| match asks("ui/notifications/size-changed", params) {
            Ok(ViewAsk::Shrink { width, height }) => (width, height),
            other => panic!("{other:?}"),
        };
        assert_eq!(size(json!({ "width": 320.6, "height": 200 })), (Some(321), Some(200)));
        assert_eq!(size(json!({ "height": -4 })), (None, Some(0)));
        assert_eq!(size(json!({ "width": 1e300, "height": "tall" })), (Some(u32::from(u16::MAX)), None));
    }

    #[test]
    fn every_request_is_answered_under_its_own_number_and_nothing_else_is() {
        let read = |said: Value| ViewMessage::read(&said.to_string());
        let ping = read(json!({ "jsonrpc": "2.0", "id": "a", "method": "ping" })).unwrap();
        let answer: Value = serde_json::from_str(&ping.answer(Ok("{}")).unwrap()).unwrap();
        assert_eq!(answer, json!({ "jsonrpc": "2.0", "id": "a", "result": {} }));
        let notice = read(json!({ "jsonrpc": "2.0", "method": "ping" })).unwrap();
        assert_eq!(notice.answer(Ok("{}")), None, "nobody waits for it");

        assert_eq!(refused(&read(json!({ "id": 7, "method": "ping" })).unwrap()), (-32_602, "Invalid request".into()));
        assert_eq!(refused(&read(json!({ "jsonrpc": "2.0", "id": 7 })).unwrap()), (-32_602, "Invalid request".into()));
        let unknown = read(json!({ "jsonrpc": "2.0", "id": 7, "method": "fs/read" })).unwrap();
        assert_eq!(refused(&unknown), (-32_601, "Method not found".into()));
        for nothing in ["", "[]", "4", "{", r#"{"method":"ping"}"#, r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#] {
            assert_eq!(ViewMessage::read(nothing), None, "{nothing}");
        }
        let denied: Value = serde_json::from_str(&ping.answer(Err(ViewRefusal::Failed)).unwrap()).unwrap();
        assert_eq!(
            denied["error"],
            json!({ "code": -32_000, "message": "Request failed", "data": { "reason": "denied" } })
        );
    }

    #[test]
    fn a_tool_its_connector_keeps_for_the_assistant_is_not_for_a_view() {
        let whom = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        assert!(
            is_for_views(None) && is_for_views(Some(&whom(&["model", "app"]))) && is_for_views(Some(&whom(&["app"])))
        );
        assert!(!is_for_views(Some(&whom(&["model"]))) && !is_for_views(Some(&[])));
    }
}
