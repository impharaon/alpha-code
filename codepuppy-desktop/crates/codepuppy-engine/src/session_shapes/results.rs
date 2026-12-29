//! What a call of one of the engine's own tools gave, out of what the engine keeps of it
//! (`packages/core/src/tool/plugin`). The words are the session domain's to make ready ([`tool_result`]); a tool with
//! nothing to show has no result.

use codepuppy_contracts::session::{ChangedRow, FileFate, FoundLine, LineChange, StepResult, TaskState};
use codepuppy_session::tool_result;
use codepuppy_workspace::{GitChangeKind, GitLineKind, ReviewBody, ReviewFile, ReviewSegment, TurnPatch, is_work_file};
use serde_json::Value;

use super::text;

/// The longest answer about a task that is read for its files (`ARTIFACT_OUTPUT_PARSE_MAX` of the released client).
const MAX_JOB_BYTES: usize = 100_000;

/// What `tool` gave: `content` is what it told the model, `metadata` what it keeps for the page.
pub(super) fn result_of(
    tool: &str,
    input: Option<&Value>,
    metadata: Option<&Value>,
    content: &[Value],
) -> Option<StepResult> {
    let [input, metadata] = [input, metadata].map(|value| value.unwrap_or(&Value::Null));
    match tool {
        "shell" | "bash" => {
            let exit = metadata.get("exit").and_then(Value::as_i64);
            Some(tool_result::wrote(&told(content), exit))
        }
        "edit" | "multiedit" => {
            let files = changed_files(metadata);
            let patches: Vec<&str> = files.iter().filter_map(|file| text(file, "patch")).collect();
            let counts = files.iter().map(lines_changed);
            let counts = counts.reduce(|(added, removed), (more, less)| (added + more, removed + less))?;
            Some(tool_result::changed(&patches, counts, || rows_of(&patches)))
        }
        "patch" | "apply_patch" => {
            let files = changed_files(metadata).iter().filter_map(|file| {
                let fate = match text(file, "status")? {
                    "added" => FileFate::Added,
                    "deleted" => FileFate::Deleted,
                    "modified" => FileFate::Modified,
                    _ => return None,
                };
                let (added, removed) = lines_changed(file);
                Some((text(file, "file")?, fate, added, removed))
            });
            Some(tool_result::files_changed(files))
        }
        "write" => {
            let path = text(input, "path").or_else(|| text(input, "filePath"))?;
            Some(tool_result::written(path, text(input, "content")?))
        }
        "glob" => {
            let answer = told(content);
            let paths = answer.lines().filter(|line| is_place(line) && *line != "No files found");
            Some(tool_result::files_found(paths, is_short(metadata)))
        }
        // A text is not shown again, only what is in a folder, and a picture or another file that came with the answer.
        "read" | "list" => {
            let answer = told(content);
            let Some(listed) = answer.strip_prefix("Read directory ") else {
                return files_beside(content).filter(|_| !is_looked_over(input, metadata, content));
            };
            let entries = listed.lines().skip(1);
            let is_short = answer.contains("\n[Output truncated. ");
            let entries = entries.filter(|entry| is_place(entry) && !entry.starts_with("[Output truncated. "));
            Some(tool_result::files_found(entries, is_short))
        }
        "grep" => {
            let answer = told(content);
            let pattern = text(input, "pattern").unwrap_or_default();
            Some(tool_result::lines_found(answer.lines().filter_map(found_line), pattern, is_short(metadata)))
        }
        "websearch" | "cloud_web_search" => {
            let answer = told(content);
            let stated: Option<Value> = answer.starts_with('{').then(|| serde_json::from_str(&answer).ok()).flatten();
            let stated = stated.as_ref().and_then(|stated| stated.get("results")).and_then(Value::as_array);
            Some(match stated {
                Some(pages) => tool_result::pages_found(
                    pages.iter().filter_map(|page| Some((text(page, "url")?, text(page, "title")))),
                ),
                None => tool_result::pages_found(answer.lines().filter_map(page_of_heading)),
            })
        }
        "todowrite" => {
            let tasks = metadata.get("todos").or_else(|| input.get("todos"))?.as_array()?;
            Some(tool_result::tasks(tasks.iter().filter_map(|task| {
                let state = match text(task, "status")? {
                    "in_progress" => TaskState::Now,
                    "completed" => TaskState::Done,
                    "cancelled" => TaskState::Dropped,
                    _ => TaskState::Waits,
                };
                Some((text(task, "content")?, state))
            })))
        }
        "question" => {
            let answers = items(metadata.get("answers"));
            let asked = items(input.get("questions")).iter().enumerate().map(|(index, asked)| {
                let options = items(asked.get("options")).iter().filter_map(|option| text(option, "label"));
                let answers = items(answers.get(index)).iter().filter_map(Value::as_str);
                (text(asked, "question").unwrap_or_default(), options.collect(), answers.collect())
            });
            Some(tool_result::answered(asked))
        }
        "read_mcp_resource" => files_beside(content),
        _ if tool.starts_with("cloud_") => files_of_task(content),
        _ => None,
    }
}

/// The files among `content` (`ToolFileContent`, `packages/schema/src/tool.ts`).
fn files_beside(content: &[Value]) -> Option<StepResult> {
    let files = content.iter().enumerate().filter(|(_, item)| text(item, "type") == Some("file"));
    tool_result::files_given(
        files.map(|(index, item)| (index, text(item, "mime").unwrap_or_default(), text(item, "name"))),
    )
}

/// Whether the assistant only looked its own document over: it says so, or what it read lies where that is done.
fn is_looked_over(input: &Value, metadata: &Value, content: &[Value]) -> bool {
    let asked = ["path", "filePath"].iter().filter_map(|field| text(input, field));
    let mut paths = asked.chain(content.iter().filter_map(|item| text(item, "name")));
    text(metadata, "codepuppyDocumentStage") == Some("inspect") || paths.any(is_work_file)
}

/// The files of a task the cloud says is done (`CloudJobStatusV1` of the platform).
fn files_of_task(content: &[Value]) -> Option<StepResult> {
    let said = content.iter().find_map(|item| text(item, "text")).filter(|said| said.len() <= MAX_JOB_BYTES)?;
    let said: Value = serde_json::from_str(said).ok()?;
    let made = items(said.get("artifacts")).iter();
    // A list of names is one as well.
    let made = made.filter_map(|file| match file.as_str() {
        Some(name) => Some((None, name)),
        None => Some((text(file, "id"), text(file, "name")?)),
    });
    let run = text(&said, "job_id").filter(|_| text(&said, "status") == Some("completed"))?;
    tool_result::files_of_task(run, made)
}

/// Whether the tool says that it left some out.
fn is_short(metadata: &Value) -> bool {
    metadata.get("truncated").and_then(Value::as_bool) == Some(true)
}

/// Whether a line of an answer names a place: what the tool says about its answer stands in brackets.
fn is_place(line: &str) -> bool {
    !line.trim().is_empty() && !line.starts_with('(')
}

/// What `render` of `grep.ts` wrote into a line: `/work/a.ts:`, or `  Line 12: text`, with a word on its hits before
/// the colon when it is cut.
fn found_line(line: &str) -> Option<FoundLine> {
    let Some(found) = line.strip_prefix("  Line ") else {
        let is_file = is_place(line) && !line.starts_with(' ');
        return line.strip_suffix(':').filter(|_| is_file).map(|path| FoundLine::File(path.to_owned()));
    };
    let digits = found.len() - found.trim_start_matches(|letter: char| letter.is_ascii_digit()).len();
    let (number, rest) = found.split_at(digits);
    let text = match rest.strip_prefix(" (") {
        Some(note) => note.split_once("): ")?.1,
        None => rest.strip_prefix(": ")?,
    };
    Some(FoundLine::Line { number: number.parse().ok()?, text: text.into(), hits: Vec::new() })
}

/// A page as `websearch.ts` writes it: `## [title](address)`.
fn page_of_heading(line: &str) -> Option<(&str, Option<&str>)> {
    let (title, url) = line.strip_prefix("## [")?.strip_suffix(')')?.rsplit_once("](")?;
    Some((url, Some(title)))
}

/// The files a tool says it changed (`packages/schema/src/file-diff.ts`).
fn changed_files(metadata: &Value) -> &[Value] {
    items(metadata.get("files"))
}

fn items(list: Option<&Value>) -> &[Value] {
    list.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// How many lines of `file` came and went.
fn lines_changed(file: &Value) -> (u32, u32) {
    let count = |of: &str| file.get(of).and_then(Value::as_u64).and_then(|count| u32::try_from(count).ok());
    (count("additions").unwrap_or_default(), count("deletions").unwrap_or_default())
}

/// The lines of `patches`, as the review of the changes takes a patch apart.
fn rows_of(patches: &[&str]) -> Vec<ChangedRow> {
    let mut rows = Vec::new();
    for patch in patches {
        let (path, patch) = (String::new(), (*patch).to_owned());
        let patch = TurnPatch { path, kind: GitChangeKind::Modified, additions: 0, deletions: 0, patch };
        let ReviewBody::Segments(segments) = ReviewFile::new(patch, "").body else { continue };
        for (at, segment) in segments.into_iter().enumerate() {
            let lines = match segment {
                ReviewSegment::Same { lines, .. } | ReviewSegment::Changed(lines) => lines,
            };
            // What is left out before the first line of a file nobody misses.
            if !rows.is_empty() && (at == 0 || lines.is_empty()) && rows.last() != Some(&ChangedRow::Gap) {
                rows.push(ChangedRow::Gap);
            }
            rows.extend(lines.into_iter().map(|line| {
                let change = match line.kind {
                    GitLineKind::Context => LineChange::Same,
                    GitLineKind::Added => LineChange::Added,
                    GitLineKind::Removed => LineChange::Removed,
                };
                ChangedRow::Line { change, old: line.old, new: line.new, text: line.text }
            }));
        }
    }
    rows
}

/// The words among `content`.
fn told(content: &[Value]) -> String {
    let words = content.iter().filter(|item| text(item, "type") == Some("text"));
    words.filter_map(|item| text(item, "text")).collect::<Vec<_>>().join("\n")
}
