//! Text that is shown as more than its lines: the rows of a table and the tree of a JSON document, both as
//! the released client reads them (`artifact-workbench/renderers/{csv-model,json-model}.ts`). A cell and a
//! value stay the words that stand in the file: a formula is never computed.

use std::fmt;
use std::sync::Arc;

use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};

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
}

impl TextTable {
    /// The table in `text`, its cells divided by `by`, or by what divides most of its first line. A line
    /// without anything on it is none of its rows.
    pub(crate) fn of(text: &str, by: Option<char>) -> Self {
        let by = by.unwrap_or_else(|| divider(text));
        let mut table = Rows::default();
        let (mut row, mut cell, mut is_quoted) = (Vec::new(), String::new(), false);
        let mut letters = text.chars().peekable();
        while let Some(letter) = letters.next() {
            match letter {
                '"' if is_quoted && letters.next_if_eq(&'"').is_some() => cell.push('"'),
                '"' if is_quoted => is_quoted = false,
                // Only the first letter of a cell begins a quotation; any other is a letter like the rest.
                '"' if cell.is_empty() => is_quoted = true,
                '\r' if !is_quoted && letters.peek() == Some(&'\n') => {}
                '\r' | '\n' if !is_quoted => {
                    end_cell(&mut row, &mut cell);
                    if !table.take(std::mem::take(&mut row)) {
                        return table.into();
                    }
                }
                _ if letter == by && !is_quoted => end_cell(&mut row, &mut cell),
                _ => cell.push(letter),
            }
        }
        if !row.is_empty() || !cell.is_empty() {
            end_cell(&mut row, &mut cell);
            table.take(row);
        }
        table.into()
    }
}

/// A table that is read.
#[derive(Default)]
struct Rows {
    rows: Vec<Vec<String>>,
    more: bool,
}

impl From<Rows> for TextTable {
    fn from(Rows { rows, more }: Rows) -> Self {
        Self { rows: rows.into(), more }
    }
}

impl Rows {
    /// Whether there is room for more rows after `row`.
    fn take(&mut self, row: Vec<String>) -> bool {
        if matches!(row.as_slice(), [only] if only.is_empty()) {
            return true;
        }
        self.more = self.rows.len() > MAX_ROWS;
        if !self.more {
            self.rows.push(row);
        }
        !self.more
    }
}

fn end_cell(row: &mut Vec<String>, cell: &mut String) {
    let cell = std::mem::take(cell);
    if row.len() < MAX_COLUMNS {
        row.push(cell);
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
        let mut tree = Lines::default();
        let mut read = serde_json::Deserializer::from_str(text);
        Line { tree: &mut tree, depth: 0, key: None }.deserialize(&mut read).ok()?;
        read.end().ok()?;
        Some(Self { lines: tree.lines.into(), more: tree.more })
    }
}

/// A tree that is read.
#[derive(Default)]
struct Lines {
    lines: Vec<JsonLine>,
    more: bool,
}

/// The place in the tree the next value goes to.
struct Line<'a> {
    tree: &'a mut Lines,
    depth: u16,
    key: Option<String>,
}

impl Line<'_> {
    fn is(self, value: JsonValue) {
        self.tree.lines.push(JsonLine { depth: self.depth, key: self.key, value });
    }

    /// Puts the line of an object or a list and has `next` read what lies in it, one after another: it gets
    /// the place of the next one, or `None` where there is no room for it, and says whether there was one.
    fn holds<E>(
        self,
        value: impl Fn(usize) -> JsonValue,
        mut next: impl FnMut(Option<Line<'_>>, usize) -> Result<bool, E>,
    ) -> Result<(), E> {
        let Self { tree, depth, key } = self;
        let at = tree.lines.len();
        tree.lines.push(JsonLine { depth, key, value: value(0) });
        let mut count = 0;
        loop {
            let has_room = depth < MAX_DEPTH && tree.lines.len() < MAX_LINES;
            let place = has_room.then(|| Line { tree: &mut *tree, depth: depth + 1, key: None });
            if !next(place, count)? {
                break;
            }
            count += 1;
            tree.more |= !has_room;
        }
        tree.lines[at].value = value(count);
        Ok(())
    }
}

impl<'de> DeserializeSeed<'de> for Line<'_> {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(self, read: D) -> Result<(), D::Error> {
        read.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Line<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON")
    }

    fn visit_bool<E>(self, value: bool) -> Result<(), E> {
        self.is(JsonValue::Bool(value));
        Ok(())
    }

    fn visit_i64<E>(self, value: i64) -> Result<(), E> {
        self.is(JsonValue::Number(value.to_string()));
        Ok(())
    }

    fn visit_u64<E>(self, value: u64) -> Result<(), E> {
        self.is(JsonValue::Number(value.to_string()));
        Ok(())
    }

    fn visit_f64<E>(self, value: f64) -> Result<(), E> {
        self.is(JsonValue::Number(value.to_string()));
        Ok(())
    }

    fn visit_str<E>(self, value: &str) -> Result<(), E> {
        let end = value.char_indices().nth(MAX_LETTERS).map(|(end, _)| end);
        let words = value[..end.unwrap_or(value.len())].to_owned();
        self.is(JsonValue::Text { words, more: end.is_some() });
        Ok(())
    }

    fn visit_unit<E>(self) -> Result<(), E> {
        self.is(JsonValue::Null);
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<(), A::Error> {
        self.holds(
            |count| JsonValue::List { count },
            |place, index| match place {
                Some(place) => Ok(list.next_element_seed(Line { key: Some(index.to_string()), ..place })?.is_some()),
                None => Ok(list.next_element::<IgnoredAny>()?.is_some()),
            },
        )
    }

    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<(), A::Error> {
        self.holds(
            |count| JsonValue::Object { count },
            |place, _| {
                let Some(key) = object.next_key::<String>()? else { return Ok(false) };
                match place {
                    Some(place) => object.next_value_seed(Line { key: Some(key), ..place })?,
                    None => drop(object.next_value::<IgnoredAny>()?),
                }
                Ok(true)
            },
        )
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
        assert_eq!((table.rows.len(), table.more), (MAX_ROWS + 1, false));
        let table = TextTable::of(&format!("{text}one more"), None);
        assert_eq!((table.rows.len(), table.more), (MAX_ROWS + 1, true));
        assert_eq!(rows(&"x,".repeat(MAX_COLUMNS + 5), None)[0].len(), MAX_COLUMNS);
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
