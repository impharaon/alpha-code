//! A connector's connection test (writer `mcp-governance`): the MCP `initialize` handshake a test
//! sends, and what the answer of a remote server says. Sending it is the host's.

use serde_json::{Value, json};

const PROTOCOL_VERSION: &str = "2025-06-18";
const REQUEST_ID: u64 = 1;

/// Request headers of the handshake. A streamable HTTP server may answer with either type.
pub const INITIALIZE_HEADERS: [(&str, &str); 2] =
    [("content-type", "application/json"), ("accept", "application/json, text/event-stream")];

/// The body of the handshake. It starts nothing beyond the server's own session.
pub fn initialize_request(client_version: &str) -> Vec<u8> {
    json!({
        "jsonrpc": "2.0",
        "id": REQUEST_ID,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "Code Puppy", "version": client_version }
        }
    })
    .to_string()
    .into_bytes()
}

/// What an answer to the handshake says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProbeAnswer {
    /// An MCP server answered the handshake.
    Answers,
    /// The server is there and asks who is calling.
    AsksForCredentials,
    /// Something answered, but not an MCP server that takes this handshake.
    NotServing,
}

fn accepts(message: &Value) -> bool {
    message.get("id").and_then(Value::as_u64) == Some(REQUEST_ID)
        && message.pointer("/result/protocolVersion").and_then(Value::as_str).is_some()
}

/// The messages of an event stream: the `data` lines of each event, joined as the format says.
fn event_data(stream: &str) -> Vec<String> {
    let mut events = Vec::new();
    let mut data: Vec<&str> = Vec::new();
    for line in stream.lines().chain([""]) {
        if line.is_empty() {
            if !data.is_empty() {
                events.push(data.join("\n"));
                data.clear();
            }
        } else if let Some(text) = line.strip_prefix("data:") {
            data.push(text.strip_prefix(' ').unwrap_or(text));
        }
    }
    events
}

/// Reads the answer of a streamable HTTP server to [`initialize_request`].
pub fn read_initialize_answer(status: u16, content_type: Option<&str>, body: &[u8]) -> ProbeAnswer {
    if matches!(status, 401 | 403) {
        return ProbeAnswer::AsksForCredentials;
    }
    if !(200..300).contains(&status) {
        return ProbeAnswer::NotServing;
    }
    let kind = content_type.and_then(|kind| kind.split(';').next()).map(str::trim).unwrap_or_default();
    let accepted = if kind.eq_ignore_ascii_case("text/event-stream") {
        let stream = String::from_utf8_lossy(body);
        event_data(&stream).iter().any(|data| serde_json::from_str(data).is_ok_and(|message| accepts(&message)))
    } else {
        serde_json::from_slice(body).is_ok_and(|message| accepts(&message))
    };
    if accepted { ProbeAnswer::Answers } else { ProbeAnswer::NotServing }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The reply of the MCP server the desktop client's engine cases run
    /// (`packages/ui-mac/src/main/package-mcp-oauth.engine.cases.ts`).
    fn reply() -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "protocolVersion": "2025-06-18",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "cp-l5-mcp", "version": "1.0.0" }
            }
        })
    }

    fn read(status: u16, kind: &str, body: &str) -> ProbeAnswer {
        read_initialize_answer(status, Some(kind), body.as_bytes())
    }

    #[test]
    fn a_handshake_is_accepted_as_json_or_as_an_event() {
        let json = reply().to_string();
        assert_eq!(read(200, "application/json; charset=utf-8", &json), ProbeAnswer::Answers);
        let stream = format!(": ping\n\nevent: message\r\ndata: {json}\r\n\r\n");
        assert_eq!(read(200, "text/event-stream", &stream), ProbeAnswer::Answers);
        assert_eq!(read(200, "Text/Event-Stream; charset=utf-8", &format!("data:{json}")), ProbeAnswer::Answers);
    }

    #[test]
    fn a_page_an_error_or_the_answer_to_something_else_is_not_a_connection() {
        let mut other = reply();
        other["id"] = json!(2);
        let refused = json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32600, "message": "no" } });
        for (status, kind, body) in [
            (200, "text/html", String::from("<html>welcome</html>")),
            (200, "application/json", other.to_string()),
            (200, "application/json", refused.to_string()),
            (200, "text/event-stream", String::from(": ping\n\n")),
            (404, "application/json", reply().to_string()),
            (503, "text/plain", String::new()),
        ] {
            assert_eq!(read(status, kind, &body), ProbeAnswer::NotServing, "{status} {kind} {body}");
        }
    }

    #[test]
    fn a_server_that_asks_who_is_calling_is_reachable_but_not_authorized() {
        assert_eq!(read(401, "application/json", "{}"), ProbeAnswer::AsksForCredentials);
        assert_eq!(read_initialize_answer(403, None, b""), ProbeAnswer::AsksForCredentials);
    }
}
