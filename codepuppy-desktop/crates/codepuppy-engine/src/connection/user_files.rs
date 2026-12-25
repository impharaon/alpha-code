//! The files the user gave to a chat or named in it, as the engine keeps the messages: only one of these may be
//! what a document is made after (`packages/ext/src/document-render.ts`).

use std::path::Path;

use serde_json::Value;

use super::EngineConnectionHandle;
use super::history::{EngineReadError, read};
use crate::attached::attached_document;
use crate::client::EngineRequest;
use crate::session_shapes::text;
use crate::sidecar_wire::{DocumentUserFile, UserFilesQuestion};

/// Messages in one page.
const PAGE: &str = "200";

impl EngineConnectionHandle {
    /// The files of the chat that asks, the oldest first, and last the one it asks about when a message of the user
    /// names it.
    pub fn user_files(&self, asked: &UserFilesQuestion) -> Result<Vec<DocumentUserFile>, EngineReadError> {
        let mut messages = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let request = EngineRequest::get(&["api", "session", &asked.caller.session, "message"]);
            let request = request.query("type", "user").query("limit", PAGE);
            // The cursor carries the order it was made with.
            let request = match &cursor {
                Some(cursor) => request.query("cursor", cursor),
                None => request.query("order", "asc"),
            };
            let mut page = read(self, &request)?;
            let next = page.get("cursor").and_then(|cursor| text(cursor, "next")).filter(|next| !next.is_empty());
            cursor = next.map(str::to_owned);
            let Some(Value::Array(of_page)) = page.get_mut("data").map(Value::take) else {
                return Err(EngineReadError::Malformed);
            };
            let is_last = of_page.is_empty() || cursor.is_none();
            messages.extend(of_page);
            if is_last {
                return Ok(files_of(&messages, asked));
            }
        }
    }
}

fn files_of(messages: &[Value], asked: &UserFilesQuestion) -> Vec<DocumentUserFile> {
    let folder = Path::new(&asked.caller.location.directory);
    // The user may have written the path as seen from the folder.
    let template = asked.template_path.as_deref();
    let inside = template.and_then(|path| Path::new(path).strip_prefix(folder).ok()?.to_str());
    let forms: Vec<_> = template.into_iter().chain(inside.filter(|inside| !inside.is_empty())).collect();
    let (mut files, mut named) = (Vec::new(), None);
    for message in messages.iter().filter(|message| text(message, "type") == Some("user")) {
        let Some(id) = text(message, "id") else { continue };
        for file in message.get("files").and_then(Value::as_array).into_iter().flatten() {
            let kept = text(file, "name").zip(text(file, "data"));
            let Some((path, size, reader)) = kept.and_then(|(name, data)| attached_document(name, data, folder)) else {
                continue;
            };
            files.push(DocumentUserFile::Attachment { message: id.to_owned(), path, size, reader });
        }
        let says = text(message, "text").unwrap_or_default();
        if let Some(path) = template.filter(|_| forms.iter().any(|form| names_path(says, form))) {
            named = Some(DocumentUserFile::MessagePath { message: id.to_owned(), path: path.to_owned() });
        }
    }
    files.extend(named);
    files
}

/// Whether `text` has `path` as a whole path: not the end of a longer one, nor followed by more of one. A name may be
/// in any script, so letters and digits of every script continue a path.
fn names_path(text: &str, path: &str) -> bool {
    let is_mark = |c: char| matches!(c, '\u{300}'..='\u{36f}' | '\u{20d0}'..='\u{20ff}' | '\u{fe00}'..='\u{fe0f}');
    let in_a_name = |c: char| c.is_alphanumeric() || is_mark(c) || c == '_';
    let continues = |c: char| in_a_name(c) || matches!(c, '-' | '/' | '\\');
    text.match_indices(path).any(|(at, _)| {
        let is_end = text[..at].chars().next_back().is_some_and(|c| continues(c) || c == '.');
        let mut behind = text[at + path.len()..].chars();
        let goes_on = match behind.next() {
            Some('.') => behind.next().is_some_and(|c| c.is_alphanumeric() || is_mark(c)),
            Some(c) => continues(c),
            None => false,
        };
        !is_end && !goes_on
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_platform::crypto::encode_base64;
    use serde_json::json;

    use super::*;
    use crate::sidecar_wire::{DocumentCaller, DocumentPlace, DocumentReader};

    fn asked(template: Option<&str>) -> UserFilesQuestion {
        let location = DocumentPlace { directory: String::from("/w/repo"), workspace: None };
        let caller = DocumentCaller { location, session: String::from("ses_1") };
        UserFilesQuestion { caller, template_path: template.map(str::to_owned) }
    }

    /// The cases are those of `packages/ui-mac/src/main/document-host.ts`.
    #[test]
    fn a_path_counts_as_named_only_when_it_stands_by_itself() {
        for said in ["照 模板.pptx 做", "模板.pptx", "用“模板.pptx”。", "模板.pptx.", "(模板.pptx),再说"]
        {
            assert!(names_path(said, "模板.pptx"), "{said}");
        }
        for said in
            ["新模板.pptx", "a/模板.pptx", "模板.pptx.bak", "模板.pptx2", "模板.pptx/x", "模板.ppt", ".模板.pptx"]
        {
            assert!(!names_path(said, "模板.pptx"), "{said}");
        }
    }

    #[test]
    fn what_was_attached_and_what_was_named_is_told_by_the_message_it_came_with() {
        let record = json!({
            "v": 1, "name": "季度.docx", "mime": "application/x", "size": 18, "reader": "word",
            "path": "attachments/6f0f7a52-0d1c-4d0c-9a44-1c5e9f0e2a11/季度.docx",
        });
        let file = |record: &Value| json!({ "name": "codepuppy-attachment.json", "data": encode_base64(record.to_string().as_bytes()) });
        let mut astray = record.clone();
        astray["path"] = json!("attachments/../../secret.docx");
        let messages = [
            json!({ "type": "user", "id": "msg_1", "text": "看看", "files": [file(&record), file(&astray), { "name": "a.png" }] }),
            json!({ "type": "assistant", "id": "msg_2", "text": "用 模板.docx" }),
            json!({ "type": "user", "id": "msg_3", "text": "照 模板.docx 做" }),
            json!({ "type": "user", "id": "msg_4", "text": "再照 /w/repo/模板.docx 做一份" }),
            json!({ "type": "user", "id": "msg_5", "text": "照 旧模板.docx 做" }),
        ];
        let attached = DocumentUserFile::Attachment {
            message: String::from("msg_1"),
            path: String::from("/w/repo/.codepuppy/attachments/6f0f7a52-0d1c-4d0c-9a44-1c5e9f0e2a11/季度.docx"),
            size: 18,
            reader: DocumentReader::Word,
        };
        assert_eq!(files_of(&messages, &asked(None)), std::slice::from_ref(&attached));
        let path = "/w/repo/模板.docx";
        let named = DocumentUserFile::MessagePath { message: String::from("msg_4"), path: String::from(path) };
        assert_eq!(files_of(&messages, &asked(Some(path))), [attached, named]);
        assert_eq!(files_of(&messages[1..], &asked(Some("/w/other/模板.docx"))), []);
    }
}
