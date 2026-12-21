//! JSONC reading for the user capability config: `//` and `/* */` comments and trailing
//! commas, with string literals (URLs, escaped quotes) left intact. Comment bytes become
//! spaces and newlines are kept, so parser line and column numbers stay those of the source.

use std::collections::BTreeMap;

use serde_json::Value;

/// Why a JSONC document could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum JsoncError {
    #[error("the configuration is not UTF-8 text")]
    NotUtf8,
    #[error("the configuration has a syntax error at line {line}, column {column}")]
    Syntax { line: usize, column: usize },
}

const BOM: &[u8] = b"\xEF\xBB\xBF";

fn position(bytes: &[u8], offset: usize) -> (usize, usize) {
    let before = &bytes[..offset.min(bytes.len())];
    let line = before.iter().filter(|byte| **byte == b'\n').count() + 1;
    let column = before.iter().rev().take_while(|byte| **byte != b'\n').count() + 1;
    (line, column)
}

/// Index just past the string literal opening at `start` (or the end of input).
fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'"' => return index + 1,
            _ => index += 1,
        }
    }
    bytes.len()
}

/// Replaces comments with spaces (keeping newlines) and drops trailing commas.
pub fn strip_jsonc(text: &[u8]) -> Result<String, JsoncError> {
    let mut out = Vec::with_capacity(text.len());
    let mut index = 0;
    if text.starts_with(BOM) {
        out.extend_from_slice(b"   ");
        index = BOM.len();
    }
    while index < text.len() {
        match (text[index], text.get(index + 1)) {
            (b'"', _) => {
                let end = string_end(text, index);
                out.extend_from_slice(&text[index..end]);
                index = end;
            }
            (b'/', Some(b'/')) => {
                while index < text.len() && text[index] != b'\n' {
                    out.push(b' ');
                    index += 1;
                }
            }
            (b'/', Some(b'*')) => {
                let opened = index;
                out.extend_from_slice(b"  ");
                index += 2;
                loop {
                    match (text.get(index), text.get(index + 1)) {
                        (Some(b'*'), Some(b'/')) => {
                            out.extend_from_slice(b"  ");
                            index += 2;
                            break;
                        }
                        (Some(byte), _) => {
                            out.push(if *byte == b'\n' { b'\n' } else { b' ' });
                            index += 1;
                        }
                        (None, _) => {
                            let (line, column) = position(text, opened);
                            return Err(JsoncError::Syntax { line, column });
                        }
                    }
                }
            }
            (byte, _) => {
                out.push(byte);
                index += 1;
            }
        }
    }
    drop_trailing_commas(&mut out);
    String::from_utf8(out).map_err(|_| JsoncError::NotUtf8)
}

fn drop_trailing_commas(bytes: &mut [u8]) {
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => index = string_end(bytes, index),
            b',' => {
                let next = bytes[index + 1..].iter().find(|byte| !byte.is_ascii_whitespace());
                if matches!(next, Some(b'}' | b']')) {
                    bytes[index] = b' ';
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
}

/// Parses JSONC into a JSON value.
pub fn parse_jsonc(text: &[u8]) -> Result<Value, JsoncError> {
    let stripped = strip_jsonc(text)?;
    serde_json::from_str(&stripped).map_err(|error| JsoncError::Syntax { line: error.line(), column: error.column() })
}

/// Where a member key sits: top level, or directly inside the top-level `parent` object.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct KeyPath {
    pub parent: Option<String>,
    pub key: String,
}

/// Source line (1-based) of each top-level key, and of each key directly inside one of the
/// `nested` top-level objects. The first occurrence wins.
pub fn key_lines(stripped: &str, nested: &[&str]) -> BTreeMap<KeyPath, usize> {
    let bytes = stripped.as_bytes();
    let mut lines = BTreeMap::new();
    let mut stack: Vec<u8> = Vec::new();
    let mut top_key: Option<String> = None;
    let mut line = 1;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\n' => line += 1,
            open @ (b'{' | b'[') => stack.push(open),
            b'}' | b']' => {
                stack.pop();
            }
            b'"' => {
                let end = string_end(bytes, index);
                let is_key = stack.last() == Some(&b'{')
                    && bytes[end..].iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b':');
                if is_key && let Ok(key) = serde_json::from_str::<String>(&stripped[index..end]) {
                    match stack.as_slice() {
                        [b'{'] => {
                            lines.entry(KeyPath { parent: None, key: key.clone() }).or_insert(line);
                            top_key = Some(key);
                        }
                        [b'{', b'{'] => {
                            if let Some(parent) = top_key.as_deref().filter(|parent| nested.contains(parent)) {
                                lines.entry(KeyPath { parent: Some(parent.to_owned()), key }).or_insert(line);
                            }
                        }
                        _ => {}
                    }
                }
                index = end;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    lines
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn comments_and_trailing_commas_are_accepted_and_strings_are_untouched() {
        let text = br#"{
  // line comment with "quotes" and https://example.test
  "url": "https://mcp.example.test/v1", /* block
     comment */ "glob": "src/**/*.ts",
  "escaped": "a \"//\" b /* c */",
  "list": [1, 2, /* tail */ ],
}
"#;
        assert_eq!(
            parse_jsonc(text).unwrap(),
            json!({
                "url": "https://mcp.example.test/v1",
                "glob": "src/**/*.ts",
                "escaped": "a \"//\" b /* c */",
                "list": [1, 2],
            })
        );
    }

    #[test]
    fn stripping_keeps_line_numbers_for_parser_errors() {
        let text = b"{\n  /* one\n two */\n  \"a\": 1\n  \"b\": 2\n}";
        assert_eq!(parse_jsonc(text), Err(JsoncError::Syntax { line: 5, column: 3 }));
        assert_eq!(parse_jsonc(b"{\n  \"a\": 1 /* open"), Err(JsoncError::Syntax { line: 2, column: 10 }));
        assert_eq!(parse_jsonc(b"\xff{}"), Err(JsoncError::NotUtf8));
        assert!(matches!(parse_jsonc(b""), Err(JsoncError::Syntax { .. })));
    }

    #[test]
    fn a_byte_order_mark_is_ignored() {
        assert_eq!(parse_jsonc(b"\xEF\xBB\xBF{\"a\": true}").unwrap(), json!({ "a": true }));
    }

    #[test]
    fn key_lines_report_top_level_and_nested_members_only() {
        let text = "{\n  \"agent\": {},\n  \"other\": { \"agent\": 1, \"command\": \"x\" },\n  \"mcp\": {\n    \"servers\": {\n      \"inner\": {}\n    },\n    \"github\": {}\n  },\n  \"note\": \"\\\"command\\\": 1\"\n}";
        let lines = key_lines(&strip_jsonc(text.as_bytes()).unwrap(), &["mcp"]);
        let at = |parent: Option<&str>, key: &str| {
            lines.get(&KeyPath { parent: parent.map(str::to_owned), key: key.to_owned() }).copied()
        };
        assert_eq!(at(None, "agent"), Some(2));
        assert_eq!(at(None, "mcp"), Some(4));
        assert_eq!(at(Some("mcp"), "servers"), Some(5));
        assert_eq!(at(Some("mcp"), "github"), Some(8));
        assert_eq!(at(None, "command"), None, "nested and quoted occurrences are not top-level keys");
        assert_eq!(at(Some("mcp"), "inner"), None);
        assert_eq!(at(Some("other"), "agent"), None, "only the requested parents are indexed");
    }
}
