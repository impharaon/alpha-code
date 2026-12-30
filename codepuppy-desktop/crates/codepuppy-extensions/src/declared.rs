//! What only whoever installs a connector that is a program can say of it: the ports and the application of this
//! computer it goes to, and what that application needs first (`ConnectorDeclarationV1` of
//! `packages/ext/host/shared/plugin-install.ts`, `declareConnector` of `packages/ui-mac/src/main/plugin-sources.ts`).

use serde_json::{Map, Value};

/// By the members of its entry.
const NEEDS: [&str; 3] = ["loopbackPorts", "setup", "appEndpoints"];
/// What the assistant is told who says so of a package without such a connector or with several
/// (`ONE_LOCAL_CONNECTOR_NEEDED`): its tool hands on no other reason.
pub const ONE_CONNECTOR_NEEDED: &str = "loopbackPorts, appEndpoints and setup go on a package with exactly one local MCP server, and this one has none or more than one. Install it without them, or build your own plugin with a single local server";

/// The one of `entries` that is a connector and a program of this computer, where there is no other. One that Docker runs
/// goes to nothing of this computer.
fn program(entries: &mut [Value]) -> Option<&mut Value> {
    let is_local = |entry: &&mut Value| entry["kind"] == "mcp" && entry["transport"] == "stdio";
    let mut programs = entries.iter_mut().filter(is_local);
    programs.next().filter(|entry| programs.next().is_none() && entry.get("container").is_none())
}

/// Has the connector of `definition` say what it needs: what is `said` of it now, and where nothing is, what the parts
/// `before` said, whose place it takes. Returns whether it has one that what is said now can be of.
pub(crate) fn declare(definition: &mut Value, said: &Map<String, Value>, mut before: Vec<Value>) -> bool {
    let entries = definition.get_mut("entries").and_then(Value::as_array_mut);
    let Some(entry) = entries.and_then(|entries| program(entries)) else { return said.is_empty() };
    let before = program(&mut before).map(Value::take).unwrap_or_default();
    for member in NEEDS {
        if let Some(needs) = said.get(member).or_else(|| before.get(member)) {
            entry[member] = needs.clone();
        }
    }
    true
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    fn said(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn connector(needs: Value) -> Value {
        let mut entry = json!({ "kind": "mcp", "transport": "stdio", "command": [["sketch-mcp"]] });
        entry.as_object_mut().unwrap().extend(said(needs));
        entry
    }

    #[test]
    fn a_connector_needs_what_was_said_of_it_last() {
        let setup = json!({ "app": { "name": "Sketchpad" } });
        let before = || vec![json!({ "kind": "skill" }), connector(json!({ "loopbackPorts": [3000], "setup": setup }))];
        let of = |now: Value| {
            let mut definition = json!({ "entries": [{ "kind": "skill" }, connector(json!({}))] });
            assert!(declare(&mut definition, &said(now), before()));
            definition["entries"][1].take()
        };
        assert_eq!(of(json!({})), before()[1], "nobody says anything else");
        let app = json!({ "bundleId": "com.example.sketch" });
        let now = json!({ "loopbackPorts": [9876], "appEndpoints": app });
        let all = json!({ "loopbackPorts": [9876], "setup": setup, "appEndpoints": app });
        assert_eq!(of(now), connector(all));
    }

    /// Nobody knows which of several it is said of, and one that has none has nothing it could be said of.
    #[test]
    fn what_is_said_of_no_connector_or_of_one_of_several_is_said_of_none() {
        let service = json!({ "kind": "mcp", "transport": "http" });
        let (one, by_docker) = (|| connector(json!({})), connector(json!({ "container": { "image": "acme/box" } })));
        for entries in [json!([]), json!([service]), json!([one(), one()]), json!([by_docker]), Value::Null] {
            let definition = json!({ "entries": entries });
            let mut now = definition.clone();
            let before = || vec![connector(json!({ "loopbackPorts": [3000] }))];
            assert!(!declare(&mut now, &said(json!({ "loopbackPorts": [3000] })), before()));
            // What the last one had is no fault of this one.
            assert!(declare(&mut now, &Map::new(), before()));
            assert_eq!(now, definition);
        }
    }
}
