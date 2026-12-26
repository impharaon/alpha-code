//! Text that is shown as more than its lines: the rows of a table and the tree of a JSON document, both as
//! the released client reads them (`artifact-workbench/renderers/{csv-model,json-model}.ts`). A cell and a
//! value stay the words that stand in the file: a formula is never computed.

use std::sync::Arc;

/// Most rows of a table shown under its head, and most cells of one.
const MAX_ROWS: usize = 500;
const MAX_COLUMNS: usize = 200;
/// Most lines of a tree shown, how deep it goes, and most letters of a string in it.
const MAX_LINES: usize = 2000;
const MAX_DEPTH: u16 = 12;
const MAX_LETTERS: usize = 200;

/// The rows of a table; the first one is its head.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextTable {
    pub rows: Arc<[Vec<String>]>,
    /// Whether the file has more rows.
    pub more: bool,
    /// Whether at least one shown row has more columns.
    pub more_columns: bool,
}

impl TextTable {
    /// The table in `text`, its cells divided by `by`, or by what divides most of its first line. A line
    /// without anything on it is none of its rows.
    pub(crate) fn of(text: &str, by: Option<char>) -> Self {
        let by = by.unwrap_or_else(|| divider(text));
        let mut table = Rows::default();
        let (mut row, mut cell, mut is_quoted, mut row_cut) = (Vec::new(), String::new(), false, false);
        let mut letters = text.chars().peekable();
        while let Some(letter) = letters.next() {
            match letter {
                '"' if is_quoted && letters.next_if_eq(&'"').is_some() => cell.push('"'),
                '"' if is_quoted => is_quoted = false,
                // Only the first letter of a cell begins a quotation; any other is a letter like the rest.
                '"' if cell.is_empty() => is_quoted = true,
                '\r' if !is_quoted && letters.peek() == Some(&'\n') => {}
                '\r' | '\n' if !is_quoted => {
                    end_cell(&mut row, &mut cell, &mut row_cut);
                    if !table.take(std::mem::take(&mut row), std::mem::take(&mut row_cut)) {
                        return table.into();
                    }
                }
                _ if letter == by && !is_quoted => end_cell(&mut row, &mut cell, &mut row_cut),
                _ => cell.push(letter),
            }
        }
        if !row.is_empty() || !cell.is_empty() {
            end_cell(&mut row, &mut cell, &mut row_cut);
            table.take(row, row_cut);
        }
        table.into()
    }
}

/// A table that is read.
#[derive(Default)]
struct Rows {
    rows: Vec<Vec<String>>,
    more: bool,
    more_columns: bool,
}

impl From<Rows> for TextTable {
    fn from(Rows { rows, more, more_columns }: Rows) -> Self {
        Self { rows: rows.into(), more, more_columns }
    }
}

impl Rows {
    /// Whether there is room for more rows after `row`.
    fn take(&mut self, row: Vec<String>, row_cut: bool) -> bool {
        if matches!(row.as_slice(), [only] if only.is_empty()) {
            return true;
        }
        self.more = self.rows.len() > MAX_ROWS;
        if !self.more {
            self.more_columns |= row_cut;
            self.rows.push(row);
        }
        !self.more
    }
}

fn end_cell(row: &mut Vec<String>, cell: &mut String, row_cut: &mut bool) {
    let cell = std::mem::take(cell);
    if row.len() < MAX_COLUMNS {
        row.push(cell);
    } else {
        *row_cut = true;
    }
}

/// What divides the cells of the first line of `text`: the most frequent of these outside of quotations.
fn divider(text: &str) -> char {
    let mut counts = [(',', 0_usize), ('\t', 0), (';', 0)];
    let mut is_quoted = false;
    for letter in text.lines().next().unwrap_or_default().chars() {
        match letter {
            '"' => is_quoted = !is_quoted,
            _ if is_quoted => {}
            _ => counts.iter_mut().filter(|(by, _)| *by == letter).for_each(|(_, count)| *count += 1),
        }
    }
    // The first of those that are as frequent.
    counts.into_iter().rev().max_by_key(|(_, count)| *count).map_or(',', |(by, _)| by)
}

/// One line of the tree of a JSON document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonLine {
    /// In how many objects and lists it lies.
    pub depth: u16,
    /// Its name in the object it lies in, or its place in the list.
    pub key: Option<String>,
    pub value: JsonValue,
}

/// What stands in a line of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonValue {
    Object {
        count: usize,
    },
    List {
        count: usize,
    },
    /// The words of a string, and whether it goes on.
    Text {
        words: String,
        more: bool,
    },
    Number(String),
    Bool(bool),
    Null,
}

/// The tree of a JSON document, line by line in the order of the file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JsonTree {
    pub lines: Arc<[JsonLine]>,
    /// Whether the document has more than these: it is longer or deeper than what is shown.
    pub more: bool,
}

impl JsonTree {
    /// The tree of `text`, `None` when it is no JSON.
    pub(crate) fn of(text: &str) -> Option<Self> {
        let mut parser = JsonParser { text, bytes: text.as_bytes(), pos: 0, tree: Lines::default() };
        parser.parse_document()?;
        Some(Self { lines: parser.tree.lines.into(), more: parser.tree.more })
    }
}

/// A tree that is read.
#[derive(Default)]
struct Lines {
    lines: Vec<JsonLine>,
    more: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    Object,
    List,
}

struct Frame {
    kind: FrameKind,
    /// Slot of this container in `Lines::lines`, or `None` when it lies past the display bounds.
    line_at: Option<usize>,
    depth: u16,
    count: usize,
}

/// Iterative RFC 8259 JSON parser that slices numbers verbatim from the input instead of converting
/// them through fixed-width integer or floating-point types.
struct JsonParser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    tree: Lines,
}

impl<'a> JsonParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next_byte(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.pos += 1;
        Some(byte)
    }

    fn next_char(&mut self) -> Option<char> {
        let rest = self.text.get(self.pos..)?;
        let ch = rest.chars().next()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn consume_bytes(&mut self, expected: &[u8]) -> Option<()> {
        let end = self.pos.checked_add(expected.len())?;
        (self.bytes.get(self.pos..end) == Some(expected)).then(|| self.pos = end)
    }

    fn parse_hex4(&mut self) -> Option<u16> {
        let mut value = 0_u16;
        for _ in 0..4 {
            let digit = match self.next_byte()? {
                b @ b'0'..=b'9' => u16::from(b - b'0'),
                b @ b'a'..=b'f' => u16::from(b - b'a' + 10),
                b @ b'A'..=b'F' => u16::from(b - b'A' + 10),
                _ => return None,
            };
            value = (value << 4) | digit;
        }
        Some(value)
    }

    /// Parses a JSON string, optionally keeping up to `max_chars` characters in `out`.
    /// Returns whether characters beyond `max_chars` were dropped.
    fn parse_string(&mut self, mut out: Option<&mut String>, max_chars: Option<usize>) -> Option<bool> {
        if self.next_byte() != Some(b'"') {
            return None;
        }
        let mut kept = 0_usize;
        let mut more = false;
        loop {
            let ch = self.next_char()?;
            let decoded = match ch {
                '"' => return Some(more),
                // RFC 8259 §7: unescaped control characters U+0000..U+001F are invalid.
                c if (c as u32) < 0x20 => return None,
                '\\' => match self.next_byte()? {
                    b'"' => '"',
                    b'\\' => '\\',
                    b'/' => '/',
                    b'b' => '\u{0008}',
                    b'f' => '\u{000C}',
                    b'n' => '\n',
                    b'r' => '\r',
                    b't' => '\t',
                    b'u' => {
                        let first = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&first) {
                            self.consume_bytes(b"\\u")?;
                            let second = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&second) {
                                return None;
                            }
                            let code = 0x10000 + (((u32::from(first) - 0xD800) << 10) | (u32::from(second) - 0xDC00));
                            char::from_u32(code)?
                        } else if (0xDC00..=0xDFFF).contains(&first) {
                            return None;
                        } else {
                            char::from_u32(u32::from(first))?
                        }
                    }
                    _ => return None,
                },
                other => other,
            };
            if let Some(buffer) = out.as_deref_mut() {
                if max_chars.is_some_and(|max| kept >= max) {
                    more = true;
                } else {
                    buffer.push(decoded);
                    kept += 1;
                }
            }
        }
    }

    fn parse_number(&mut self) -> Option<&'a str> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.next_byte()? {
            b'0' => {
                if self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    return None;
                }
            }
            b'1'..=b'9' => {
                while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
            _ => return None,
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !self.next_byte().is_some_and(|byte| byte.is_ascii_digit()) {
                return None;
            }
            while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !self.next_byte().is_some_and(|byte| byte.is_ascii_digit()) {
                return None;
            }
            while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        self.text.get(start..self.pos)
    }

    fn next_object_entry(&mut self, frame: &mut Frame) -> Option<Option<(u16, Option<String>)>> {
        let has_room = frame.line_at.is_some() && frame.depth < MAX_DEPTH && self.tree.lines.len() < MAX_LINES;
        let key = if has_room {
            let mut key = String::new();
            self.parse_string(Some(&mut key), None)?;
            Some(key)
        } else {
            self.parse_string(None, None)?;
            None
        };
        self.skip_ws();
        if self.next_byte() != Some(b':') {
            return None;
        }
        frame.count += 1;
        self.tree.more |= frame.line_at.is_some() && !has_room;
        Some(has_room.then(|| (frame.depth + 1, key)))
    }

    fn next_list_entry(&mut self, frame: &mut Frame) -> Option<(u16, Option<String>)> {
        let has_room = frame.line_at.is_some() && frame.depth < MAX_DEPTH && self.tree.lines.len() < MAX_LINES;
        let index = frame.count;
        frame.count += 1;
        self.tree.more |= frame.line_at.is_some() && !has_room;
        has_room.then(|| (frame.depth + 1, Some(index.to_string())))
    }

    fn parse_document(&mut self) -> Option<()> {
        let mut stack: Vec<Frame> = Vec::new();
        let mut place: Option<(u16, Option<String>)> = Some((0, None));
        loop {
            self.skip_ws();
            match self.peek()? {
                b'{' => {
                    self.pos += 1;
                    self.skip_ws();
                    let (line_at, depth) = match place.take() {
                        Some((depth, key)) => {
                            let at = self.tree.lines.len();
                            self.tree.lines.push(JsonLine { depth, key, value: JsonValue::Object { count: 0 } });
                            (Some(at), depth)
                        }
                        None => (None, 0),
                    };
                    if self.peek() == Some(b'}') {
                        self.pos += 1;
                    } else {
                        let mut frame = Frame { kind: FrameKind::Object, line_at, depth, count: 0 };
                        place = self.next_object_entry(&mut frame)?;
                        stack.push(frame);
                        continue;
                    }
                }
                b'[' => {
                    self.pos += 1;
                    self.skip_ws();
                    let (line_at, depth) = match place.take() {
                        Some((depth, key)) => {
                            let at = self.tree.lines.len();
                            self.tree.lines.push(JsonLine { depth, key, value: JsonValue::List { count: 0 } });
                            (Some(at), depth)
                        }
                        None => (None, 0),
                    };
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                    } else {
                        let mut frame = Frame { kind: FrameKind::List, line_at, depth, count: 0 };
                        place = self.next_list_entry(&mut frame);
                        stack.push(frame);
                        continue;
                    }
                }
                b'"' => {
                    if let Some((depth, key)) = place.take() {
                        let mut words = String::new();
                        let more = self.parse_string(Some(&mut words), Some(MAX_LETTERS))?;
                        self.tree.lines.push(JsonLine { depth, key, value: JsonValue::Text { words, more } });
                    } else {
                        self.parse_string(None, None)?;
                    }
                }
                b'-' | b'0'..=b'9' => {
                    let raw = self.parse_number()?;
                    if let Some((depth, key)) = place.take() {
                        self.tree.lines.push(JsonLine { depth, key, value: JsonValue::Number(raw.to_owned()) });
                    }
                }
                b't' => {
                    self.consume_bytes(b"true")?;
                    if let Some((depth, key)) = place.take() {
                        self.tree.lines.push(JsonLine { depth, key, value: JsonValue::Bool(true) });
                    }
                }
                b'f' => {
                    self.consume_bytes(b"false")?;
                    if let Some((depth, key)) = place.take() {
                        self.tree.lines.push(JsonLine { depth, key, value: JsonValue::Bool(false) });
                    }
                }
                b'n' => {
                    self.consume_bytes(b"null")?;
                    if let Some((depth, key)) = place.take() {
                        self.tree.lines.push(JsonLine { depth, key, value: JsonValue::Null });
                    }
                }
                _ => return None,
            }

            loop {
                self.skip_ws();
                let Some(frame) = stack.last_mut() else {
                    return (self.pos == self.bytes.len()).then_some(());
                };
                match (frame.kind, self.peek()) {
                    (FrameKind::Object, Some(b',')) => {
                        self.pos += 1;
                        self.skip_ws();
                        place = self.next_object_entry(frame)?;
                        break;
                    }
                    (FrameKind::Object, Some(b'}')) => {
                        self.pos += 1;
                        let closed = stack.pop()?;
                        if let Some(at) = closed.line_at {
                            self.tree.lines[at].value = JsonValue::Object { count: closed.count };
                        }
                    }
                    (FrameKind::List, Some(b',')) => {
                        self.pos += 1;
                        place = self.next_list_entry(frame);
                        break;
                    }
                    (FrameKind::List, Some(b']')) => {
                        self.pos += 1;
                        let closed = stack.pop()?;
                        if let Some(at) = closed.line_at {
                            self.tree.lines[at].value = JsonValue::List { count: closed.count };
                        }
                    }
                    _ => return None,
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn rows(text: &str, by: Option<char>) -> Vec<Vec<String>> {
        TextTable::of(text, by).rows.to_vec()
    }

    #[test]
    fn a_table_has_the_cells_that_stand_in_the_file() {
        assert_eq!(
            rows("Region,Total\r\n\"North, East\",\"a \"\"b\"\"\nc\"\r\n\r\n=1+1,", None),
            [["Region", "Total"], ["North, East", "a \"b\"\nc"], ["=1+1", ""],]
        );
        // What divides the first line divides them all, unless the file says it itself.
        assert_eq!(rows("a;b,c;d\n1;2;3", None), [["a", "b,c", "d"], ["1", "2", "3"]]);
        assert_eq!(rows("a\tb,c,d", Some('\t')), [["a", "b,c,d"]]);
        assert_eq!(rows("5\" pipe,x", None), [["5\" pipe", "x"]]);
        assert_eq!(rows("\n\n", None), Vec::<Vec<String>>::new());
    }

    #[test]
    fn a_long_table_is_cut_after_its_first_rows_and_says_so() {
        let text: String = (0..=MAX_ROWS).map(|row| format!("{row}\n")).collect();
        let table = TextTable::of(&text, None);
        assert_eq!((table.rows.len(), table.more, table.more_columns), (MAX_ROWS + 1, false, false));
        let table = TextTable::of(&format!("{text}one more"), None);
        assert_eq!((table.rows.len(), table.more, table.more_columns), (MAX_ROWS + 1, true, false));
        let exact_wide = TextTable::of(&vec!["x"; MAX_COLUMNS].join(","), None);
        assert_eq!((exact_wide.rows[0].len(), exact_wide.more_columns), (MAX_COLUMNS, false));
        let wide = TextTable::of(&"x,".repeat(MAX_COLUMNS + 5), None);
        assert_eq!((wide.rows[0].len(), wide.more, wide.more_columns), (MAX_COLUMNS, false, true));
    }

    #[test]
    fn a_document_is_a_tree_in_the_order_of_the_file() {
        let tree = JsonTree::of(r#"{"z": [1, -2.5, null], "a": {"__proto__": true}, "s": "words"}"#).unwrap();
        let line = |depth, key: Option<&str>, value| JsonLine { depth, key: key.map(str::to_owned), value };
        assert!(!tree.more);
        assert_eq!(
            *tree.lines,
            [
                line(0, None, JsonValue::Object { count: 3 }),
                line(1, Some("z"), JsonValue::List { count: 3 }),
                line(2, Some("0"), JsonValue::Number("1".into())),
                line(2, Some("1"), JsonValue::Number("-2.5".into())),
                line(2, Some("2"), JsonValue::Null),
                line(1, Some("a"), JsonValue::Object { count: 1 }),
                line(2, Some("__proto__"), JsonValue::Bool(true)),
                line(1, Some("s"), JsonValue::Text { words: "words".into(), more: false }),
            ]
        );
        assert_eq!(JsonTree::of("{\"a\": 1,}"), None);
        assert_eq!(JsonTree::of("1 2"), None);
    }

    #[test]
    fn numbers_in_a_document_stay_exactly_as_written_in_the_file() {
        let raw = r#"{"id":18446744073709551617,"neg":-9223372036854775809,"price":12.30,"precise":0.12345678901234567890123456789,"exp":1e5,"huge":1e400}"#;
        let tree = JsonTree::of(raw).unwrap();
        let numbers: Vec<(&str, &str)> = tree
            .lines
            .iter()
            .filter_map(|line| match (&line.key, &line.value) {
                (Some(key), JsonValue::Number(value)) => Some((key.as_str(), value.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            numbers,
            [
                ("id", "18446744073709551617"),
                ("neg", "-9223372036854775809"),
                ("price", "12.30"),
                ("precise", "0.12345678901234567890123456789"),
                ("exp", "1e5"),
                ("huge", "1e400"),
            ]
        );
        // Escaped UTF-16 surrogate pairs decode cleanly; invalid RFC 8259 numbers and strings are rejected.
        let emoji = JsonTree::of(r#""\uD83D\uDE00""#).unwrap();
        assert_eq!(emoji.lines[0].value, JsonValue::Text { words: String::from("😀"), more: false });
        for invalid in ["01", "-01", "1.", "+1", "1e", "1e+", r#""\uD800""#, "\"a\nb\"", "[1,]", "{\"a\":1,}"] {
            assert_eq!(JsonTree::of(invalid), None, "invalid JSON must be rejected: {invalid}");
        }
    }

    #[test]
    fn a_large_document_is_shown_in_part_and_still_read_to_its_end() {
        let long = format!("[{}]", vec!["0"; MAX_LINES * 2].join(","));
        let tree = JsonTree::of(&long).unwrap();
        assert_eq!((tree.lines.len(), tree.more), (MAX_LINES, true));
        assert_eq!(tree.lines[0].value, JsonValue::List { count: MAX_LINES * 2 });
        assert_eq!(JsonTree::of(&format!("[{}", vec!["0"; MAX_LINES * 2].join(","))), None, "its end is missing");

        let deep = format!("{}{}", "[".repeat(40), "]".repeat(40));
        let tree = JsonTree::of(&deep).unwrap();
        assert_eq!((tree.lines.len(), tree.more), (usize::from(MAX_DEPTH) + 1, true));
        assert_eq!(tree.lines.last().unwrap().value, JsonValue::List { count: 1 });

        let tree = JsonTree::of(&format!("\"{}\"", "\u{5b57}".repeat(MAX_LETTERS + 1))).unwrap();
        let JsonValue::Text { words, more: true } = &tree.lines[0].value else { panic!("{tree:?}") };
        assert_eq!(words.chars().count(), MAX_LETTERS);
    }
}
