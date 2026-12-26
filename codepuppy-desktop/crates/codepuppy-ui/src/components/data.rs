//! `TableView` and `JsonView`: what a file of data says, as the preview shows it.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use rune::{El, TextStyle, TxHandler, col, memo, row, text};

use super::code::{Lines, columns_of, look};
use super::draw::{Draw, outlined, ringed};
use super::{ChoiceLabel, Fact, NodeKey, Part, Role};
use crate::icons::{IconName, icon};
use crate::theme::{Palette, Swatch, Tone};
use crate::tokens::radius;

/// How high the line of a word is, for its size.
const LEADING: f32 = 1.5;

/// The room at both sides of a cell and over and under it, the line after it, and the widest one there is.
const SIDE: f32 = 10.0;
const ABOVE: f32 = 5.0;
const LINE: f32 = 1.0;
const WIDEST: f32 = 360.0;
/// How many of the longest cells of a column are measured: the one with most letters need not be the widest.
const MEASURED: usize = 3;

/// How far the lines in an object stand to the right of it.
const STEP: f32 = 18.0;
/// How deep a document is open until the user opens or closes something.
const OPEN: u16 = 2;

/// The rows of a table as they stand in the file. The first one is its head and stays while the others scroll
/// under it. A cell is one line, cut where it is too long; a table wider than its page scrolls sideways.
///
/// It is as high as its rows, and makes those in view of the page around it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TableView {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub rows: Arc<[Vec<String>]>,
}

impl TableView {
    /// `label` is read: the name of the file. Give the same `Arc` while the rows are the same.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, rows: Arc<[Vec<String>]>) -> TableView {
        TableView { key: key.into(), label: label.into(), rows }
    }

    /// How wide each column is with its sides.
    fn widths(&self, style: TextStyle) -> Vec<f32> {
        let columns = self.rows.iter().map(Vec::len).max().unwrap_or_default();
        let width = |column: usize| {
            let cells = self.rows.iter().filter_map(|row| row.get(column));
            let mut cells: Vec<(usize, &str)> = cells.map(|cell| (columns_of(cell, 1), cell.as_str())).collect();
            cells.sort_unstable_by_key(|(letters, _)| std::cmp::Reverse(*letters));
            // No letter is narrower than a fourth of the size, so the rest of a long one is cut anyway.
            let letters = (WIDEST / style.size) as usize * 4;
            let widest = cells.iter().take(MEASURED).map(|(_, cell)| {
                let shown: String = cell.chars().take(letters).map(on_one_line).collect();
                rune::text::measure(&shown, &[], style, None).0
            });
            (widest.fold(0.0, f32::max).ceil() + 1.0 + 2.0 * SIDE + LINE).min(WIDEST)
        };
        (0..columns).map(width).collect()
    }
}

/// A cell stands on one line, also where the file has several in it.
fn on_one_line(letter: char) -> char {
    if letter.is_control() { ' ' } else { letter }
}

impl Part for TableView {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Table
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let label = draw.say(&self.label);
        // What is remembered holds the rows, so no others can lie where they do.
        let version = (self.rows.as_ptr() as usize, self.rows.len(), &label, look(draw));
        memo(self.key.to_string(), version, || self.drawn(draw, &label))
    }
}

impl TableView {
    fn drawn(&self, draw: &Draw<'_>, label: &str) -> El {
        let palette = draw.palette();
        let scale = &draw.theme.typography;
        let line = (scale.small * LEADING).round();
        let height = line + 2.0 * ABOVE + LINE;
        let style = scale.regular(scale.small).lh(line);
        let head = scale.strong(scale.small).lh(line);
        let widths: Rc<[f32]> = self.widths(head).into();
        let least = widths.iter().sum::<f32>();
        let key = self.key.to_string();

        let cells = {
            let (rows, widths) = (Arc::clone(&self.rows), Rc::clone(&widths));
            move |index: usize, style: TextStyle, role: &'static str| {
                let cells = widths.iter().enumerate().map(|(column, width)| {
                    let words: String =
                        rows[index].get(column).map_or("", String::as_str).chars().map(on_one_line).collect();
                    let cell = text(words.clone()).font(style).color(palette.text_primary.color());
                    let cell = cell.shrink().truncate().selectable(true).help_when_truncated(words);
                    let is_last = column + 1 == widths.len();
                    row()
                        .role(role)
                        .column_index(column + 1)
                        .flex_basis(*width)
                        .grow(*width)
                        .h(height)
                        .items_center()
                        .px(SIDE)
                        .border_sides([0.0, if is_last { 0.0 } else { LINE }, 0.0, 0.0], palette.border_faint.color())
                        .child(cell)
                });
                let line = row().role("row").row_index(index + 1).w_full().h(height).children(cells);
                line.border_sides([0.0, 0.0, LINE, 0.0], palette.border_faint.color())
            }
        };
        let has_head = !self.rows.is_empty();
        let heads = has_head.then(|| {
            cells(0, head, "columnheader")
                .key(format!("{key}:head"))
                .fill(palette.subtle_background.color())
                .sticky_top(0.0)
        });
        let count = self.rows.len().saturating_sub(1);
        let lines = Lines { key: format!("{key}:row"), count, height, version: self.rows.as_ptr() as u64 };
        let lines = lines.made(move |index| cells(index + 1, style, "cell")).w_full();
        let table = col().role(Role::Table.aria()).label(label.to_owned()).w_full().min_w(least);
        let table = table.row_count(self.rows.len()).column_count(widths.len()).children(heads).child(lines);
        let scroller = col()
            .key(format!("{key}:rows"))
            .w_full()
            .scroll_x()
            .focusable(true)
            .focus_ring(1.5, -1.5, palette.focus_ring.color())
            .on_key_handler(super::code::pages(key.clone()))
            .child(col().child(table));
        let frame = col().key(key).w_full().radius(radius::MD);
        outlined(frame, palette.border_faint).padding(LINE).child(scroller)
    }
}

/// One line of a [`JsonView`]: a value, and where it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct JsonRow {
    /// In how many objects and lists it lies.
    pub depth: u16,
    /// Its name in the object it lies in, or its place in the list.
    pub name: Option<String>,
    pub value: JsonWords,
}

/// What a value of a [`JsonView`] says.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum JsonWords {
    /// An object or a list, and how much is in it. What is shown of that are the deeper rows after it.
    Object(usize),
    List(usize),
    /// The words of a string, and whether it goes on.
    Text {
        words: String,
        more: bool,
    },
    Number(String),
    /// `true`, `false` and `null`.
    Word(&'static str),
}

/// A JSON document, value under value. What lies in an object or a list folds under it; a press on its line
/// opens and closes it. Two levels are open at first.
///
/// It is as high as the lines that are to be seen, and makes those in view of the page around it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct JsonView {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub rows: Arc<[JsonRow]>,
}

impl JsonView {
    /// `label` is read: the name of the file.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, rows: impl Into<Arc<[JsonRow]>>) -> JsonView {
        JsonView { key: key.into(), label: label.into(), rows: rows.into() }
    }

    /// The rows that lie in no closed one, each with whether it is open itself.
    fn seen(&self, is_open: impl Fn(usize, bool) -> bool) -> Vec<(usize, bool)> {
        let mut seen = Vec::with_capacity(self.rows.len());
        let mut closed = None;
        for (index, line) in self.rows.iter().enumerate() {
            if closed.is_some_and(|depth| line.depth > depth) {
                continue;
            }
            let holds = matches!(line.value, JsonWords::Object(_) | JsonWords::List(_));
            let is_open = holds && is_open(index, line.depth < OPEN);
            closed = (holds && !is_open).then_some(line.depth);
            seen.push((index, is_open));
        }
        seen
    }
}

/// The key of the line `index` of a [`JsonView`] keyed `key`, counted without what lies in closed ones.
pub fn json_row_key(key: &str, index: usize) -> String {
    format!("{key}:line{}", index + 1)
}

impl JsonWords {
    /// How it is written, and in what colour.
    fn written(&self, palette: &Palette) -> (String, Swatch) {
        let ink = |tone| palette.tone(tone).foreground;
        match self {
            Self::Object(count) => (format!("{{{count}}}"), palette.text_muted),
            Self::List(count) => (format!("[{count}]"), palette.text_muted),
            Self::Text { words, more } => (format!("\"{words}{}\"", if *more { "…" } else { "" }), ink(Tone::Success)),
            Self::Number(number) => (number.clone(), ink(Tone::Warning)),
            Self::Word(word) => ((*word).to_owned(), ink(Tone::Info)),
        }
    }
}

impl Part for JsonView {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Tree
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        // What was folded in one document is not folded in another.
        let mut hasher = DefaultHasher::new();
        self.rows.hash(&mut hasher);
        let digest = hasher.finish();
        let fold = move |index: usize| format!("{digest:x}:{index}");
        let seen: Rc<[(usize, bool)]> =
            self.seen(|index, at_first| draw.memory.is_unfolded(&fold(index), at_first)).into();
        let mut hasher = DefaultHasher::new();
        (digest, &seen, look(draw)).hash(&mut hasher);
        let version = hasher.finish();

        let palette = draw.palette();
        let scale = &draw.theme.typography;
        let line = (scale.small * LEADING).round();
        let height = line + 2.0;
        let style = scale.code(scale.small).lh(line);
        let (key, rows, memory) = (self.key.to_string(), Arc::clone(&self.rows), draw.memory.clone());
        let made = {
            let seen = Rc::clone(&seen);
            move |at: usize| {
                let (index, is_open) = seen[at];
                let shown = &rows[index];
                let (words, ink) = shown.value.written(palette);
                let holds = matches!(shown.value, JsonWords::Object(_) | JsonWords::List(_));
                let said = shown.name.as_ref().map(|name| format!("{name}: ")).unwrap_or_default() + &words;
                let arrow = holds.then(|| {
                    icon(if is_open { IconName::ChevronDown } else { IconName::ChevronRight }, 12.0, palette.text_muted)
                });
                let part =
                    |words: String, ink: Swatch| text(words).font(style).color(ink.color()).nowrap().selectable(true);
                let name = shown.name.clone().map(|name| part(name, palette.accent));
                let colon = shown.name.is_some().then(|| part(String::from(": "), palette.text_muted));
                let line = row()
                    .role(Role::TreeItem.aria())
                    .label(said)
                    .level(u32::from(shown.depth) + 1)
                    .h(height)
                    .items_center()
                    .pl(4.0 + STEP * f32::from(shown.depth))
                    .pr(4.0)
                    .radius(radius::XS)
                    .child(row().w(16.0).children(arrow))
                    .children(name)
                    .children(colon)
                    .child(part(words, ink));
                if !holds {
                    return line;
                }
                let (memory, fold) = (memory.clone(), fold(index));
                let turn = TxHandler::any(move |_| memory.unfold(&fold, !is_open));
                let line = line.focusable(true).expanded(is_open).hover_fill(palette.overlay_hover.color());
                ringed(line, palette).press_on_return().on_press(turn)
            }
        };
        let lines = Lines { key: format!("{key}:line"), count: seen.len(), height, version };
        let rows = col().key(format!("{key}:lines")).w_full().scroll_x().child(col().child(lines.made(made).w_full()));
        col().key(key).role(Role::Tree.aria()).label(draw.say(&self.label)).w_full().child(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_lies_in_a_closed_object_is_not_seen() {
        let row = |depth, value| JsonRow { depth, name: None, value };
        let view = JsonView::new(
            "json",
            String::from("a.json"),
            vec![
                row(0, JsonWords::Object(2)),
                row(1, JsonWords::List(1)),
                row(2, JsonWords::Object(1)),
                row(3, JsonWords::Word("true")),
                row(1, JsonWords::Word("null")),
            ],
        );
        let seen = |is_open: &dyn Fn(usize, bool) -> bool| {
            view.seen(is_open).into_iter().map(|(index, _)| index).collect::<Vec<_>>()
        };
        assert_eq!(seen(&|_, at_first| at_first), [0, 1, 2, 4], "two levels are open");
        assert_eq!(seen(&|_, _| true), [0, 1, 2, 3, 4]);
        assert_eq!(seen(&|index, _| index != 1), [0, 1, 4]);
        assert_eq!(seen(&|_, _| false), [0]);
    }

    #[test]
    fn a_column_is_as_wide_as_its_widest_cell_and_no_wider_than_it_may() {
        let rows: Arc<[Vec<String>]> = [vec!["Region", "b"], vec!["x", &"long ".repeat(99)], vec!["y"]]
            .map(|row| row.into_iter().map(str::to_owned).collect())
            .into();
        let widths = TableView::new("table", String::from("a.csv"), rows).widths(TextStyle::new(12.5, 400.0));
        assert_eq!(widths.len(), 2);
        assert!(widths[0] > 50.0 && widths[0] < 90.0, "{widths:?}");
        assert_eq!(widths[1], WIDEST);
    }
}
