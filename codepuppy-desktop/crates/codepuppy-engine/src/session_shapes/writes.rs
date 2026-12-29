//! What the tool calls of a stored message wrote, and the sessions its subagents worked in. Only a tool
//! whose provenance says that the application supplies it counts; any other may call itself anything.

use codepuppy_contracts::entities::{SessionId, ToolAuthority, ToolOrigin};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_workspace::{ToolWrite, WriteKind};
use serde_json::Value;

use super::{StoredTool, StoredToolStatus, ToolDisplay, answer_of, text};

/// The tool that makes and checks documents, as its provenance names it.
const DOCUMENT_TOOL: (&str, &str) = ("codepuppy_document", "codepuppy:document");
/// Its member of the metadata (`packages/util/src/codepuppy-document.ts`).
const DOCUMENT_KEY: &str = "codepuppyDocument";

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct MessageWrites {
    pub writes: Vec<ToolWrite>,
    pub children: Vec<SessionId>,
}

/// The file the engine's own `tool` was to change or write.
pub(super) fn written_by<'a>(tool: &str, input: &'a Value) -> Option<&'a str> {
    let is_one = matches!(tool, "write" | "edit" | "multiedit");
    text(input, "path").or_else(|| text(input, "filePath")).filter(|path| is_one && !path.is_empty())
}

pub(crate) fn writes_of(message: &Value) -> MessageWrites {
    let mut found = MessageWrites::default();
    for tool in message.get("content").and_then(Value::as_array).into_iter().flatten() {
        if text(tool, "type") == Some("tool") {
            read_call(tool, &mut found);
        }
    }
    found
}

/// Adds what `tool` wrote to `found`. A call that has not ended, failed or has another shape wrote nothing.
fn read_call(tool: &Value, found: &mut MessageWrites) -> Option<()> {
    use serde::Deserialize;
    let at = tool.get("time")?.get("completed")?.as_i64()?;
    let StoredTool { state, .. } = StoredTool::deserialize(tool).ok()?;
    if !matches!(state.status, StoredToolStatus::Completed) {
        return None;
    }
    let display = ToolDisplay::of_metadata(Some(&state.metadata))?;
    read_ended(&display, (&state.input, &state.metadata, &state.content), at, found)
}

/// The files a call that ended well made, or wrote as a whole.
pub(super) fn made_by(
    display: &ToolDisplay,
    (input, metadata, content): (Option<&Value>, Option<&Value>, &[Value]),
) -> Vec<String> {
    let (mut found, nothing) = (MessageWrites::default(), Value::Null);
    read_ended(display, (input.unwrap_or(&nothing), metadata.unwrap_or(&nothing), content), 0, &mut found);
    found.writes.into_iter().filter(|wrote| wrote.kind != WriteKind::Changed).map(|wrote| wrote.path).collect()
}

fn read_ended(
    ToolDisplay { identity, authority, readable, .. }: &ToolDisplay,
    (input, metadata, content): (&Value, &Value, &[Value]),
    at: i64,
    found: &mut MessageWrites,
) -> Option<()> {
    let mut wrote = |path: &str, kind| found.writes.push(ToolWrite { path: path.to_owned(), at, kind });
    let is_own = matches!(identity.source, ToolOrigin::Builtin | ToolOrigin::BuiltinV2) && identity.origin.is_empty();
    match (is_own, identity.name.as_str(), authority) {
        (true, "write", _) => {
            wrote(written_by("write", input)?, WriteKind::Whole);
        }
        (true, "patch" | "apply_patch", _) => {
            for file in metadata.get("files")?.as_array()? {
                let is_new = text(file, "status") == Some("added");
                if let Some(path) = text(file, "file") {
                    wrote(path, if is_new { WriteKind::Whole } else { WriteKind::Changed });
                }
            }
        }
        (true, "subagent" | "task", _) => {
            found.children.push(SessionId::new(text(metadata, "sessionID")?).ok()?);
        }
        (_, name, ToolAuthority::CodepuppyBundled { .. })
            if identity.source == ToolOrigin::Plugin
                && (name, readable.as_deref()) == (DOCUMENT_TOOL.0, Some(DOCUMENT_TOOL.1)) =>
        {
            let said = metadata.get(DOCUMENT_KEY)?;
            let (artifact, is_checked) = (said.get("artifact")?, text(said, "outcome") == Some("rendered"));
            // What was made is often the very file it was made from.
            for (path, digest) in [("sourcePath", "sourceSha256"), ("artifactPath", "artifactSha256")] {
                let (path, digest) = (text(artifact, path)?, Sha256Digest::parse_hex(text(artifact, digest)?).ok()?);
                wrote(path, WriteKind::Document { passed: is_checked.then_some(digest) });
            }
        }
        // The host answers a cloud tool with the file it saved, after it compared it with the cloud's own.
        (_, _, ToolAuthority::CodepuppyCloud { .. }) => {
            let said = answer_of(content)?;
            let passed = text(&said, "sha256").and_then(|digest| Sha256Digest::parse_hex(digest).ok());
            wrote(text(&said, "saved_path")?, WriteKind::Document { passed });
        }
        _ => {}
    }
    Some(())
}
