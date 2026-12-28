//! What a call of one of the engine's own tools gave, out of what the engine keeps of it
//! (`packages/core/src/tool/plugin`). The words are the session domain's to make ready ([`tool_result`]); a tool with
//! nothing to show has no result.

use codepuppy_contracts::session::StepResult;
use codepuppy_session::tool_result;
use serde_json::Value;

use super::text;

/// What `tool` gave: `content` is what it told the model, `metadata` what it keeps for the page.
pub(super) fn result_of(tool: &str, metadata: Option<&Value>, content: &[Value]) -> Option<StepResult> {
    let metadata = metadata.unwrap_or(&Value::Null);
    match tool {
        "shell" | "bash" => {
            let exit = metadata.get("exit").and_then(Value::as_i64);
            Some(tool_result::wrote(&told(content), exit))
        }
        _ => None,
    }
}

/// The words among `content`.
fn told(content: &[Value]) -> String {
    let words = content.iter().filter(|item| text(item, "type") == Some("text"));
    words.filter_map(|item| text(item, "text")).collect::<Vec<_>>().join("\n")
}
