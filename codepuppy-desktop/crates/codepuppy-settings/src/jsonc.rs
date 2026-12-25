//! Minimal JSONC support for the user capability document: strict validation (comments and
//! trailing commas allowed) and edits of single members that leave every other byte of the
//! document, comments included, exactly as the user wrote it.

use serde_json::{Map, Value};

/// Why a document cannot be used as a capability document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsoncError {
    /// Not UTF-8, not JSONC, or an unclosed string or comment.
    Malformed,
    /// Valid JSONC whose root is not an object.
    NotAnObject,
}

const BOM: char = '\u{feff}';

fn body_start(text: &str) -> usize {
    if text.starts_with(BOM) { BOM.len_utf8() } else { 0 }
}

/// Strict JSON text of a JSONC document: comments become spaces, trailing commas are dropped.
fn to_strict(text: &str) -> Result<String, JsoncError> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut last_significant: Option<usize> = None;
    let mut index = body_start(text);
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b'"' => {
                let end = skip_string(bytes, index).ok_or(JsoncError::Malformed)?;
                out.extend_from_slice(&bytes[index..end]);
                last_significant = Some(out.len() - 1);
                index = end;
            }
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                let close = text.get(index + 2..).and_then(|rest| rest.find("*/")).ok_or(JsoncError::Malformed)?;
                out.push(b' ');
                index += close + 4;
            }
            b'}' | b']' => {
                if let Some(at) = last_significant
                    && out[at] == b','
                {
                    out[at] = b' ';
                }
                out.push(byte);
                last_significant = Some(out.len() - 1);
                index += 1;
            }
            _ => {
                out.push(byte);
                if !byte.is_ascii_whitespace() {
                    last_significant = Some(out.len() - 1);
                }
                index += 1;
            }
        }
    }
    // Only ASCII bytes were replaced, so the output is still the UTF-8 it came from.
    String::from_utf8(out).map_err(|_| JsoncError::Malformed)
}

/// Parses the document's root object.
pub fn parse_object(text: &str) -> Result<Map<String, Value>, JsoncError> {
    let strict = to_strict(text)?;
    match serde_json::from_str::<Value>(&strict) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(JsoncError::NotAnObject),
        Err(_) => Err(JsoncError::Malformed),
    }
}

/// Index just past the string literal that starts at `start` (an opening quote).
fn skip_string(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'"' => return Some(index + 1),
            _ => index += 1,
        }
    }
    None
}

/// Index just past the comment that starts at `start`; `None` when none does.
fn skip_comment(text: &str, start: usize) -> Option<usize> {
    let rest = text.as_bytes().get(start..)?;
    let length = match rest {
        [b'/', b'/', ..] => rest.iter().position(|byte| *byte == b'\n'),
        [b'/', b'*', ..] => text.get(start + 2..).and_then(|rest| rest.find("*/")).map(|close| close + 4),
        _ => return None,
    };
    Some(length.map_or(text.len(), |length| start + length))
}

/// Skips white space and comments.
fn skip_trivia(text: &str, mut index: usize) -> usize {
    let bytes = text.as_bytes();
    loop {
        if bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        } else if let Some(end) = skip_comment(text, index) {
            index = end;
        } else {
            return index;
        }
    }
}

/// The comments of `text`, each as it is written.
pub fn comments(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let (mut found, mut index) = (Vec::new(), 0);
    while index < bytes.len() {
        if bytes[index] == b'"' {
            index = skip_string(bytes, index).unwrap_or(bytes.len());
        } else if let Some(end) = skip_comment(text, index) {
            found.extend(text.get(index..end).map(str::trim_end));
            index = end;
        } else {
            index += 1;
        }
    }
    found
}

/// Whether two values say the same in the same order, however each is laid out.
pub fn says_the_same(one: &str, other: &str) -> Result<bool, JsoncError> {
    let said = |text: &str| -> Result<Vec<u8>, JsoncError> {
        let strict = to_strict(text)?.into_bytes();
        let (mut said, mut index) = (Vec::with_capacity(strict.len()), 0);
        while index < strict.len() {
            let end = if strict[index] == b'"' { skip_string(&strict, index) } else { Some(index + 1) };
            let part = &strict[index..end.ok_or(JsoncError::Malformed)?];
            if !part[0].is_ascii_whitespace() {
                said.extend_from_slice(part);
            }
            index += part.len();
        }
        Ok(said)
    };
    Ok(one == other || said(one)? == said(other)?)
}

/// Index just past the value that starts at `start`.
fn skip_value(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    match bytes.get(start)? {
        b'"' => skip_string(bytes, start),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut index = start;
            while index < bytes.len() {
                match bytes[index] {
                    b'"' => {
                        index = skip_string(bytes, index)?;
                        continue;
                    }
                    b'/' if matches!(bytes.get(index + 1), Some(b'/' | b'*')) => {
                        index = skip_trivia(text, index);
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth = depth.checked_sub(1)?;
                        if depth == 0 {
                            return Some(index + 1);
                        }
                    }
                    _ => {}
                }
                index += 1;
            }
            None
        }
        _ => {
            let mut index = start;
            while let Some(&byte) = bytes.get(index) {
                let comment = byte == b'/' && matches!(bytes.get(index + 1), Some(b'/' | b'*'));
                if matches!(byte, b',' | b'}' | b']') || byte.is_ascii_whitespace() || comment {
                    break;
                }
                index += 1;
            }
            (index > start).then_some(index)
        }
    }
}

/// One top-level member, by byte offsets into the document.
#[derive(Clone, Debug)]
struct Member {
    key: String,
    key_start: usize,
    value_start: usize,
    value_end: usize,
    comma: Option<usize>,
}

/// The root object's members, in document order, and its braces.
#[derive(Clone, Debug)]
struct Root {
    open: usize,
    close: usize,
    members: Vec<Member>,
}

fn scan_root(text: &str) -> Result<Root, JsoncError> {
    parse_object(text)?;
    let bytes = text.as_bytes();
    let open = skip_trivia(text, body_start(text));
    if bytes.get(open) != Some(&b'{') {
        return Err(JsoncError::NotAnObject);
    }
    let mut members = Vec::new();
    let mut index = open + 1;
    loop {
        index = skip_trivia(text, index);
        match bytes.get(index) {
            Some(b'}') => return Ok(Root { open, close: index, members }),
            Some(b'"') => {}
            _ => return Err(JsoncError::Malformed),
        }
        let key_start = index;
        let key_end = skip_string(bytes, key_start).ok_or(JsoncError::Malformed)?;
        let key: String = serde_json::from_str(text.get(key_start..key_end).ok_or(JsoncError::Malformed)?)
            .map_err(|_| JsoncError::Malformed)?;
        index = skip_trivia(text, key_end);
        if bytes.get(index) != Some(&b':') {
            return Err(JsoncError::Malformed);
        }
        let value_start = skip_trivia(text, index + 1);
        let value_end = skip_value(text, value_start).ok_or(JsoncError::Malformed)?;
        index = skip_trivia(text, value_end);
        let comma = (bytes.get(index) == Some(&b',')).then_some(index);
        if comma.is_some() {
            index += 1;
        }
        members.push(Member { key, key_start, value_start, value_end, comma });
    }
}

/// A member key occurs more than once, so an edit would be ambiguous.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DuplicateKey;

/// Why a member edit was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    Document(JsoncError),
    Duplicate(DuplicateKey),
}

impl From<JsoncError> for EditError {
    fn from(error: JsoncError) -> Self {
        Self::Document(error)
    }
}

fn line_start(text: &str, at: usize) -> usize {
    text.get(..at).and_then(|head| head.rfind('\n')).map_or(0, |newline| newline + 1)
}

/// Indentation of the line holding `at`, when only white space precedes it on that line.
fn indent_before(text: &str, at: usize) -> Option<&str> {
    let start = line_start(text, at);
    text.get(start..at).filter(|prefix| prefix.chars().all(|c| c == ' ' || c == '\t'))
}

fn newline_of(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Pretty JSON of `value`, continuation lines indented to sit under a member at `indent`.
fn render_value(value: &Value, indent: &str, newline: &str) -> String {
    let pretty = serde_json::to_string_pretty(value).unwrap_or_else(|_| String::from("null"));
    pretty.split('\n').collect::<Vec<_>>().join(&format!("{newline}{indent}"))
}

fn find_member<'a>(root: &'a Root, key: &str) -> Result<Option<&'a Member>, DuplicateKey> {
    let mut matches = root.members.iter().filter(|member| member.key == key);
    let first = matches.next();
    if matches.next().is_some() { Err(DuplicateKey) } else { Ok(first) }
}

/// The members of the object `text`, in the order they are written, each with its value as it is written.
pub fn members(text: &str) -> Result<Vec<(String, &str)>, EditError> {
    let root = scan_root(text)?;
    let mut members: Vec<(String, &str)> = Vec::with_capacity(root.members.len());
    for Member { key, value_start, value_end, .. } in root.members {
        if members.iter().any(|(earlier, _)| *earlier == key) {
            return Err(EditError::Duplicate(DuplicateKey));
        }
        members.push((key, text.get(value_start..value_end).unwrap_or_default()));
    }
    Ok(members)
}

fn splice(text: &str, start: usize, end: usize, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len() + replacement.len());
    out.push_str(text.get(..start).unwrap_or_default());
    out.push_str(replacement);
    out.push_str(text.get(end..).unwrap_or_default());
    out
}

/// Sets top-level `key` to `value`: replaces the existing value in place, or appends a member.
pub fn set_member(text: &str, key: &str, value: &Value) -> Result<String, EditError> {
    let newline = newline_of(text);
    put_member(text, "", key, |indent| render_value(value, indent, newline))
}

/// Writes `value`, as it is written in another document, at `path` below the root; `None` takes the member
/// out. The objects it is in have to be there.
pub fn write_at(text: &str, path: &[String], value: Option<&str>) -> Result<String, EditError> {
    write_below(text, "", path, value)
}

/// The same in the object `text`, whose own line is indented by `outer`.
fn write_below(text: &str, outer: &str, path: &[String], value: Option<&str>) -> Result<String, EditError> {
    let (key, below) = path.split_first().ok_or(JsoncError::NotAnObject)?;
    if below.is_empty() {
        return match value {
            Some(value) => put_member(text, outer, key, |_| value.to_owned()),
            None => remove_member(text, key),
        };
    }
    let root = scan_root(text)?;
    let member = find_member(&root, key).map_err(EditError::Duplicate)?.ok_or(JsoncError::NotAnObject)?;
    let inner = text.get(member.value_start..member.value_end).unwrap_or_default();
    let inner = write_below(inner, indent_before(text, member.key_start).unwrap_or(outer), below, value)?;
    Ok(splice(text, member.value_start, member.value_end, &inner))
}

/// Sets `key` of the object `text`, whose own line is indented by `outer`, to what `value` writes for a
/// member at an indentation.
fn put_member(text: &str, outer: &str, key: &str, value: impl Fn(&str) -> String) -> Result<String, EditError> {
    let root = scan_root(text)?;
    let newline = newline_of(text);
    if let Some(member) = find_member(&root, key).map_err(EditError::Duplicate)? {
        let indent = indent_before(text, member.key_start).unwrap_or(outer);
        return Ok(splice(text, member.value_start, member.value_end, &value(indent)));
    }
    let indent = root
        .members
        .first()
        .and_then(|first| indent_before(text, first.key_start))
        .filter(|indent| !indent.is_empty())
        .map_or_else(|| format!("{outer}  "), str::to_owned);
    let quoted = serde_json::to_string(key).unwrap_or_else(|_| String::from("\"\""));
    let rendered = format!("{quoted}: {}", value(&indent));
    let Some(last) = root.members.last() else {
        let inner = text.get(root.open + 1..root.close).unwrap_or_default();
        if inner.trim().is_empty() {
            let rendered = format!("{newline}{indent}{rendered}{newline}{outer}");
            return Ok(splice(text, root.open + 1, root.close, &rendered));
        }
        return Ok(splice(text, root.open + 1, root.open + 1, &format!("{newline}{indent}{rendered}")));
    };
    let shares_line = |first: &Member| !text.get(root.open..first.key_start).unwrap_or_default().contains('\n');
    let gap =
        if root.members.first().is_some_and(shares_line) { String::from(" ") } else { format!("{newline}{indent}") };
    Ok(match last.comma {
        // Keep the document's trailing-comma style.
        Some(comma) => splice(text, comma + 1, comma + 1, &format!("{gap}{rendered},")),
        None => splice(text, last.value_end, last.value_end, &format!(",{gap}{rendered}")),
    })
}

/// Removes top-level `key`; comments around it stay. Absent keys leave the text unchanged.
pub fn remove_member(text: &str, key: &str) -> Result<String, EditError> {
    let root = scan_root(text)?;
    let Some(position) = root.members.iter().position(|member| member.key == key) else {
        return Ok(text.to_owned());
    };
    find_member(&root, key).map_err(EditError::Duplicate)?;
    let member = &root.members[position];
    let bytes = text.as_bytes();
    let mut end = member.comma.map_or(member.value_end, |comma| comma + 1);
    while matches!(bytes.get(end), Some(b' ' | b'\t')) {
        end += 1;
    }
    // A member alone on its line takes the whole line with it; otherwise only its own span goes.
    // Lines are never joined, so a comment before the member can never swallow what follows.
    let line = line_start(text, member.key_start);
    let newline = match (bytes.get(end), bytes.get(end + 1)) {
        (Some(b'\n'), _) => Some(1),
        (Some(b'\r'), Some(b'\n')) => Some(2),
        _ => None,
    };
    let start = match newline {
        Some(length) if indent_before(text, member.key_start).is_some() => {
            end += length;
            line
        }
        _ => member.key_start,
    };
    let removed = splice(text, start, end, "");
    match (member.comma, position.checked_sub(1).and_then(|previous| root.members[previous].comma)) {
        // The last member without a trailing comma: the separator before it goes too.
        (None, Some(separator)) => Ok(splice(&removed, separator, separator + 1, "")),
        _ => Ok(removed),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn accepts_comments_and_trailing_commas_and_refuses_the_rest() {
        let text = "\u{feff}{\n  // servers\n  \"mcp\": { \"a\": { \"type\": \"local\", }, }, /* end */\n}\n";
        assert_eq!(parse_object(text).unwrap()["mcp"]["a"]["type"], "local");
        assert_eq!(parse_object("{\"url\": \"http://x//not-a-comment\"}").unwrap()["url"], "http://x//not-a-comment");
        assert_eq!(parse_object("[1]"), Err(JsoncError::NotAnObject));
        assert_eq!(parse_object("\"text\""), Err(JsoncError::NotAnObject));
        for bad in ["", "{", "{\"a\": }", "{\"a\" 1}", "{/* open", "{\"a\": \"unclosed}", "{} {}"] {
            assert_eq!(parse_object(bad), Err(JsoncError::Malformed), "{bad:?}");
        }
    }

    #[test]
    fn replacing_a_value_keeps_every_other_byte() {
        let text = "{\n  // keep me\n  \"theme\": \"dark\", // user\n  \"plugin\": [\"a\"],\n  \"zeta\": 1\n}\n";
        let next = set_member(text, "plugin", &json!(["a", "b"])).unwrap();
        assert_eq!(
            next,
            "{\n  // keep me\n  \"theme\": \"dark\", // user\n  \"plugin\": [\n    \"a\",\n    \"b\"\n  ],\n  \"zeta\": 1\n}\n"
        );
        assert_eq!(parse_object(&next).unwrap()["zeta"], 1);
    }

    #[test]
    fn appending_follows_the_document_layout() {
        assert_eq!(set_member("{}", "agent", &json!({})).unwrap(), "{\n  \"agent\": {}\n}");
        assert_eq!(
            set_member("{\n\t\"a\": 1\n}", "plugin", &json!(["x"])).unwrap(),
            "{\n\t\"a\": 1,\n\t\"plugin\": [\n\t  \"x\"\n\t]\n}"
        );
        assert_eq!(set_member("{\n  \"a\": 1,\n}", "mcp", &json!({})).unwrap(), "{\n  \"a\": 1,\n  \"mcp\": {},\n}");
        assert_eq!(set_member("{ // only a note\n}", "mcp", &json!({})).unwrap(), "{\n  \"mcp\": {} // only a note\n}");
        assert_eq!(
            set_member("{\r\n  \"a\": 1\r\n}", "mcp", &json!({})).unwrap(),
            "{\r\n  \"a\": 1,\r\n  \"mcp\": {}\r\n}"
        );
    }

    #[test]
    fn removing_drops_the_member_and_its_separator_only() {
        let text = "{\n  \"a\": 1,\n  // about b\n  \"b\": 2,\n  \"c\": 3\n}";
        assert_eq!(remove_member(text, "b").unwrap(), "{\n  \"a\": 1,\n  // about b\n  \"c\": 3\n}");
        assert_eq!(remove_member(text, "c").unwrap(), "{\n  \"a\": 1,\n  // about b\n  \"b\": 2\n}");
        assert_eq!(remove_member("{\n  \"a\": 1\n}", "a").unwrap(), "{\n}");
        assert_eq!(remove_member(text, "missing").unwrap(), text);
        assert!(parse_object(&remove_member(text, "a").unwrap()).is_ok());
        // Inline members: a line comment before the removed member must not capture the next one.
        let inline = "{\"a\": 1, // note\n\"b\": 2, \"c\": 3}";
        let next = remove_member(inline, "b").unwrap();
        assert_eq!(next, "{\"a\": 1, // note\n\"c\": 3}");
        assert_eq!(parse_object(&next).unwrap().len(), 2);
        assert_eq!(remove_member("{\"a\": 1, \"b\": 2}", "b").unwrap(), "{\"a\": 1 }");
        let trailing_note = "{\n  \"a\": 1,\n  \"b\": 2, // about b\n  \"c\": 3\n}";
        assert_eq!(remove_member(trailing_note, "b").unwrap(), "{\n  \"a\": 1,\n  // about b\n  \"c\": 3\n}");
    }

    #[test]
    fn a_member_below_the_root_is_written_as_it_stands_in_the_other_document() {
        let at = |path: &str| path.split('.').map(str::to_owned).collect::<Vec<_>>();
        let text = "{\n  \"mcp\": {\n    // ours\n    \"servers\": {},\n    \"timeout\": 1\n  },\n}\n";
        let server = "{ \"type\": \"local\" /* here */ }";
        let one = write_at(text, &at("mcp.servers.a"), Some(server)).unwrap();
        assert_eq!(one, text.replace("{}", &format!("{{\n      \"a\": {server}\n    }}")));
        let two = write_at(&one, &at("mcp.servers.b"), Some("{}")).unwrap();
        assert_eq!(two, one.replace(server, &format!("{server},\n      \"b\": {{}}")));
        assert_eq!(write_at(&two, &at("mcp.servers.b"), None).unwrap(), one);
        assert_eq!(write_at(&one, &at("mcp.timeout"), Some("[1, 2]")).unwrap(), one.replace(": 1", ": [1, 2]"));
        // What stands on one line stays on it.
        let inline = "{ \"mcp\": { \"servers\": { \"a\": {} } } }";
        assert_eq!(
            write_at(inline, &at("mcp.servers.b"), Some("1")).unwrap(),
            inline.replace("{} }", "{}, \"b\": 1 }")
        );
        assert!(write_at(text, &at("agents.a"), Some("{}")).is_err(), "there is no object to write it into");
    }

    #[test]
    fn comments_are_told_from_what_a_document_says() {
        let text = "{ // one\r\n  \"url\": \"http://x/*no*/\", /* two\n lines */ \"a\": [1, 2,] // three";
        assert_eq!(comments(text), ["// one", "/* two\n lines */", "// three"]);
        assert_eq!(says_the_same("{ \"a\": [1, 2,] /* x */ }", "{\"a\":[1,2]}"), Ok(true));
        assert_eq!(says_the_same("{\"a\": 1, \"b\": 2}", "{\"b\": 2, \"a\": 1}"), Ok(false), "the order counts");
        assert_eq!(says_the_same("\"a b\"", "\"ab\""), Ok(false));
    }

    #[test]
    fn duplicate_keys_make_an_edit_ambiguous() {
        let text = "{\"mcp\": {}, \"mcp\": {\"x\": {}}}";
        assert_eq!(set_member(text, "mcp", &json!({})), Err(EditError::Duplicate(DuplicateKey)));
        assert_eq!(remove_member(text, "mcp"), Err(EditError::Duplicate(DuplicateKey)));
        assert!(set_member(text, "plugin", &json!([])).is_ok(), "other keys stay editable");
    }

    #[test]
    fn escaped_keys_are_matched_by_their_value() {
        let text = "{\"pl\\u0075gin\": []}";
        assert_eq!(set_member(text, "plugin", &json!(["x"])).unwrap(), "{\"pl\\u0075gin\": [\n  \"x\"\n]}");
    }
}
