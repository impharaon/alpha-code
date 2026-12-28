//! Which files of messages a call was to read, and what became of that. A model calls the readers of this computer
//! itself or has a program call them.

use codepuppy_contracts::entities::ToolOrigin;
use codepuppy_session::timeline::{FileReading, ReadingFault, ReadingOutcome};
use codepuppy_session::tool_display::ToolCallStatus;
use serde_json::Value;

use super::{ToolIdentity, ToolReport, text};
use crate::attached::{address_of, read_by};

/// What the readings of `report` came to.
pub(super) fn readings_of(report: &ToolReport<'_>) -> Vec<FileReading> {
    let Some(ToolIdentity { source, origin, name }) = report.display.map(|display| &display.identity) else {
        return Vec::new();
    };
    match (source, origin.as_str(), name.as_str()) {
        (ToolOrigin::Mcp, connector, tool) => {
            let url = report.input.and_then(|input| read_by(connector, tool, input));
            let reading = url.and_then(|url| Some(FileReading { url, outcome: outcome_of(report)? }));
            reading.into_iter().collect()
        }
        (ToolOrigin::Builtin | ToolOrigin::BuiltinV2, "", "execute") => {
            let calls = report.metadata.and_then(|metadata| metadata.get("toolCalls")).and_then(Value::as_array);
            calls.into_iter().flatten().filter_map(reading_in).collect()
        }
        _ => Vec::new(),
    }
}

fn outcome_of(report: &ToolReport<'_>) -> Option<ReadingOutcome> {
    Some(match report.status {
        ToolCallStatus::Pending | ToolCallStatus::Running => ReadingOutcome::AtWork,
        ToolCallStatus::Completed if is_blank(report.content.unwrap_or_default()) => ReadingOutcome::Blank,
        ToolCallStatus::Completed => ReadingOutcome::Read,
        ToolCallStatus::Error => {
            let why = report.error.and_then(|error| text(error, "message"));
            ReadingOutcome::Failed(why.map_or(ReadingFault::Unsaid, fault_of))
        }
        ToolCallStatus::Unknown | ToolCallStatus::NotRun => return None,
    })
}

/// What `why`, the words of the engine for a call that failed, says of the reader.
fn fault_of(why: &str) -> ReadingFault {
    if why.contains("is not available") {
        return ReadingFault::NotRunning;
    }
    let letters: String =
        why.to_ascii_lowercase().chars().filter(|letter| !matches!(letter, ' ' | '_' | '-')).collect();
    let is_late = letters.contains("timeout") || letters.contains("timedout");
    if is_late { ReadingFault::TimedOut } else { ReadingFault::Unreadable }
}

/// Whether `answer` is that of the reader for PDF (`{ path, pages }`, `packages/ext/resources/office-mcp/server.py`)
/// and has no word on any page.
fn is_blank(answer: &[Value]) -> bool {
    let said = answer.first().and_then(|first| text(first, "text"));
    let answer: Option<Value> = said.and_then(|said| serde_json::from_str(said).ok());
    let pages = answer.as_ref().and_then(|answer| answer.get("pages")).and_then(Value::as_array);
    pages.is_some_and(|pages| pages.iter().all(|page| page.as_str().is_some_and(|words| words.trim().is_empty())))
}

/// The reading that `call` was, one of those a program made: `{ tool: "<connector>.<tool>", status, input? }`
/// (`packages/core/src/codemode/tool.ts`). Of a copy the shipped extension says which it is as `attachment`, also where
/// it hides what the call was given (`packages/ext/src/secret-mask.ts`). Nothing says why one failed.
fn reading_in(call: &Value) -> Option<FileReading> {
    let (connector, tool) = text(call, "tool")?.split_once('.')?;
    let stated = text(call, "attachment").and_then(address_of);
    let url = stated.or_else(|| read_by(connector, tool, call.get("input")?))?;
    let outcome = match text(call, "status")? {
        "running" => ReadingOutcome::AtWork,
        "completed" => ReadingOutcome::Read,
        "error" => ReadingOutcome::Failed(ReadingFault::Unsaid),
        _ => return None,
    };
    Some(FileReading { url, outcome })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use codepuppy_session::timeline::PartPayload;
    use serde_json::json;

    use super::super::{ToolDisplays, project_message};
    use super::*;

    const COPY: &str = "attachments/0f0e0d0c-0b0a-0908-0706-050403020100/合同.pdf";

    /// What the engine keeps of a call of `name` of `origin`, whose provenance the extension wrote.
    fn stored(origin: &str, name: &str, mut state: Value) -> Value {
        let source = if origin.is_empty() { "builtin" } else { "mcp" };
        state["metadata"]["codepuppyDisplay"] = json!({
            "identity": { "source": source, "origin": origin, "name": name }, "technicalId": name,
            "authority": { "kind": "not-asserted" }, "location": { "kind": "local" },
        });
        json!({ "type": "tool", "id": "call_1", "name": name, "time": { "created": 1, "ran": 2 }, "state": state })
    }

    fn told(call: Value) -> Vec<(String, ReadingOutcome)> {
        let message = json!({ "id": "msg_1", "type": "assistant", "content": [call] });
        let told = project_message(&message, None, &ToolDisplays::default());
        let [part] = told[0].parts.as_slice() else { panic!("{told:?}") };
        let PartPayload::ToolCall(call) = &part.payload else { panic!("{part:?}") };
        call.facts
            .readings
            .iter()
            .flat_map(|readings| readings.iter())
            .map(|reading| (reading.url.clone(), reading.outcome))
            .collect()
    }

    fn answer(text: &str) -> Value {
        json!([{ "type": "text", "text": text }])
    }

    /// `read_pdf` of `packages/ext/resources/office-mcp/server.py`; the errors are those of
    /// `packages/core/src/tool.ts` and of that server.
    #[test]
    fn a_reader_that_was_called_says_what_became_of_the_file() {
        use ReadingFault::{NotRunning, TimedOut, Unreadable, Unsaid};
        let input = json!({ "path": format!("/Users/a/project/.codepuppy/{COPY}") });
        let state = |status: &str, more: Value| {
            let mut state = json!({ "status": status, "input": input, "metadata": {} });
            state.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            state
        };
        let pages = |pages: &[&str]| json!({ "content": answer(&json!({ "path": "/x", "pages": pages }).to_string()) });
        let failed = |why: &str| json!({ "content": [], "error": { "type": "unknown", "message": why } });
        for (status, more, expected) in [
            ("running", json!({}), Some(ReadingOutcome::AtWork)),
            ("completed", pages(&["甲方", ""]), Some(ReadingOutcome::Read)),
            ("completed", pages(&["", " \n"]), Some(ReadingOutcome::Blank)),
            ("completed", json!({ "content": answer("no json") }), Some(ReadingOutcome::Read)),
            (
                "error",
                failed("Tool is not available for this request: read_pdf"),
                Some(ReadingOutcome::Failed(NotRunning)),
            ),
            ("error", failed("MCP error -32001: Request timed out"), Some(ReadingOutcome::Failed(TimedOut))),
            ("error", failed("file does not exist: /x"), Some(ReadingOutcome::Failed(Unreadable))),
            ("error", json!({ "content": [] }), Some(ReadingOutcome::Failed(Unsaid))),
            // Its engine was gone before it was done.
            ("error", json!({ "error": { "type": "aborted", "message": "Tool execution interrupted: gone" } }), None),
        ] {
            let expected: Vec<_> =
                expected.into_iter().map(|outcome| (format!(".codepuppy/{COPY}"), outcome)).collect();
            assert_eq!(
                told(stored("codepuppy-pdf", "read_pdf", state(status, more.clone()))),
                expected,
                "{status} {more}"
            );
        }
        // The tools of others, and files that no message carries.
        for (origin, name) in
            [("codepuppy-word", "read_pdf"), ("pdf", "read_pdf"), ("codepuppy-pdf", "write_pdf"), ("", "read")]
        {
            assert_eq!(told(stored(origin, name, state("completed", json!({})))), [], "{origin} {name}");
        }
        for path in ["/Users/a/合同.pdf", "/x/.codepuppy/attachments/1/a.pdf", ".codepuppy/attachments"] {
            let state = json!({ "status": "completed", "input": { "path": path }, "metadata": {} });
            assert_eq!(told(stored("codepuppy-pdf", "read_pdf", state)), [], "{path}");
        }
        let clip = |source: Value| {
            let state = json!({ "status": "completed", "input": { "source": source }, "metadata": {} });
            told(stored("codepuppy-video", "transcript", state))
        };
        let read = [(String::from("/Users/a/站会.mp4"), ReadingOutcome::Read)];
        assert_eq!(clip(json!({ "kind": "path", "path": "/Users/a/站会.mp4" })), read);
        assert_eq!(clip(json!({ "kind": "url", "path": "/Users/a/站会.mp4" })), []);
    }

    /// The rows are those of `packages/core/src/codemode/tool.ts` with what `withAttachments` and `hiddenMetadata` of
    /// `packages/ext/src/secret-mask.ts` make of them.
    #[test]
    fn a_program_says_what_became_of_every_file_its_calls_were_to_read() {
        let named = |name: &str| format!("attachments/0f0e0d0c-0b0a-0908-0706-050403020100/{name}");
        let path = |name: &str| json!({ "path": format!("/Users/a/project/.codepuppy/{}", named(name)) });
        let rows = json!([
            { "tool": "codepuppy-word.read_docx", "status": "completed", "input": path("a.docx"), "attachment": named("a.docx") },
            { "tool": "codepuppy-excel.read_xlsx", "status": "error", "attachment": named("b.xlsx") },
            { "tool": "codepuppy-powerpoint.read_pptx", "status": "running", "input": path("c.pptx") },
            { "tool": "codepuppy-pdf.read_pdf", "status": "interrupted", "input": path("d.pdf") },
            { "tool": "codepuppy-pdf.read_pdf", "status": "completed", "input": { "path": "/Users/a/e.pdf" } },
            { "tool": "docs.read_docx", "status": "completed", "input": path("f.docx") },
            { "tool": "codepuppy-video.transcript", "status": "completed",
              "input": { "source": { "kind": "path", "path": "/Users/a/g.mp4" } } },
            "no row", { "tool": "codepuppy-word.read_docx" },
        ]);
        let state = json!({ "status": "completed", "input": { "code": "…" }, "metadata": { "toolCalls": rows } });
        let copy = |name: &str| format!(".codepuppy/{}", named(name));
        let expected = [
            (copy("a.docx"), ReadingOutcome::Read),
            (copy("b.xlsx"), ReadingOutcome::Failed(ReadingFault::Unsaid)),
            (copy("c.pptx"), ReadingOutcome::AtWork),
            (String::from("/Users/a/g.mp4"), ReadingOutcome::Read),
        ];
        assert_eq!(told(stored("", "execute", state)), expected);
        assert_eq!(told(stored("", "execute", json!({ "status": "completed", "metadata": {} }))), []);
    }
}
