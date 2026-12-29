//! The connectors a step could not use.

use codepuppy_contracts::entities::ToolOrigin;
use codepuppy_session::tool_display::ToolCallStatus;
use serde_json::Value;

use super::{ToolDisplay, script_calls, text};

/// The connectors a call of which failed in the step of `display` that ended as `status`: the one of the step itself, by
/// its name, or those the script of an `execute` called, as that wrote them. Such a script may well have come to its end.
pub(super) fn failed_in(
    display: Option<&ToolDisplay>,
    metadata: Option<&Value>,
    status: ToolCallStatus,
) -> Vec<String> {
    let Some(display) = display else { return Vec::new() };
    if display.identity.source == ToolOrigin::Mcp {
        let is_failed = status == ToolCallStatus::Error;
        return is_failed.then(|| display.identity.origin.clone()).into_iter().collect();
    }
    let failed = script_calls(display, metadata).filter(|row| text(row, "status") == Some("error"));
    let mut connectors: Vec<String> = Vec::new();
    for (connector, _) in failed.filter_map(|row| text(row, "tool")?.split_once('.')) {
        if !connectors.iter().any(|known| known == connector) {
            connectors.push(connector.to_owned());
        }
    }
    connectors
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_session::timeline::PartPayload;
    use serde_json::json;

    use super::super::{ToolDisplays, project_message};
    use super::*;

    /// The rows are those of `packages/core/src/codemode/tool.ts`: of a call that failed it keeps what the script called and
    /// nothing the policy knows of it.
    #[test]
    fn a_step_names_the_connectors_a_call_of_which_failed_and_no_other() {
        let told = |source: &str, origin: &str, name: &str, status: &str, rows: Value| {
            let display = json!({
                "identity": { "source": source, "origin": origin, "name": name }, "technicalId": name,
                "authority": { "kind": "not-asserted" }, "location": { "kind": "local" },
            });
            let metadata = json!({ "codepuppyDisplay": display, "toolCalls": rows });
            let state = json!({ "status": status, "input": {}, "metadata": metadata });
            let call = json!({ "type": "tool", "id": "call_1", "name": name, "time": { "created": 1, "ran": 2 }, "state": state });
            let message = json!({ "id": "msg_1", "type": "assistant", "content": [call] });
            let told = project_message(&message, None, &ToolDisplays::default());
            let [part] = told[0].parts.as_slice() else { panic!("{told:?}") };
            let PartPayload::ToolCall(call) = &part.payload else { panic!("{part:?}") };
            call.facts.failed_connectors.as_ref().map(|failed| failed.join(" "))
        };
        let call = |status| told("mcp", "acme:notes", "note_add", status, json!([]));
        assert_eq!(call("error"), Some(String::from("acme:notes")));
        assert_eq!((call("completed"), call("running")), (None, None));

        let row = |tool: &str, status: &str| json!({ "tool": tool, "status": status });
        let rows = json!([
            row("acme_notes.note_add", "error"),
            row("acme_notes.note_list", "error"),
            row("board.card_add", "completed"),
            row("mail.send", "interrupted"),
            row("plans.read", "running"),
            row("search", "error"),
            "no row", { "tool": "calendar.day" },
            row("wiki.page", "error"),
        ]);
        for status in ["completed", "error"] {
            let failed = Some(String::from("acme_notes wiki"));
            assert_eq!(told("builtin", "", "execute", status, rows.clone()), failed, "a script that is {status}");
        }
        assert_eq!(told("plugin", "", "execute", "completed", rows), None, "the script of a stranger is no script");
    }
}
