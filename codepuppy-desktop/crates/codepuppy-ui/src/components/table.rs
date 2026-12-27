//! `DataTable`: rows of facts under the heads of their columns.

use rune::{El, TxHandler, col, row};

use super::draw::{Draw, empty_cell, outlined, ringed, soft, wrapping_row};
use super::item::item_key;
use super::layout::{Ink, Text, TextSize, Weight};
use super::{ChoiceLabel, Fact, Node, NodeKey, OptionalLabel, Part, Role, Stack};
use crate::icons::{IconName, icon};
use crate::tokens::radius;

mod order;

pub use order::SortBy;
pub(super) use order::order_of;

/// One column of a [`DataTable`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DataColumn {
    pub label: ChoiceLabel,
    pub is_end: bool,
    pub is_sortable: bool,
    pub is_muted: bool,
    pub is_tabular: bool,
    pub width: Option<u16>,
}

impl DataColumn {
    /// The column of the buttons has no head: `String::new()`.
    pub fn new(label: impl Into<ChoiceLabel>) -> DataColumn {
        let label = label.into();
        DataColumn { label, is_end: false, is_sortable: false, is_muted: false, is_tabular: false, width: None }
    }

    with! {
        /// Numbers and buttons: at the right end, each digit as wide as the others.
        fn end() => is_end = true;
        /// Dates and times: each digit as wide as the others.
        fn digits() => is_tabular = true;
        /// A press on its head sorts the rows by it: up, down, and as the page gave them.
        fn sortable() => is_sortable = true;
        /// What is seldom read: its words are quiet.
        fn muted() => is_muted = true;
        /// This wide with its sides, and wider only where its widest cell needs that. The columns without a width
        /// then share what is left of the page, and words that are longer than their column are cut off.
        fn wide(points: u16) => width = Some(points);
    }
}

/// What stands in one place of a [`DataTable`]: made from words, or with [`DataCell::nodes`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DataCell {
    pub words: Option<ChoiceLabel>,
    pub nodes: Vec<Node>,
    pub sort_by: Option<SortBy>,
}

impl DataCell {
    pub fn new(words: impl Into<OptionalLabel>) -> DataCell {
        DataCell { words: words.into().0, ..DataCell::default() }
    }

    /// Nodes of the page, without words of its own.
    pub fn nodes(nodes: Vec<Node>) -> DataCell {
        DataCell { nodes, ..DataCell::default() }
    }

    with! {
        /// Nodes after the words.
        fn then(nodes: Vec<Node>) => nodes = nodes;
        /// What the rows are sorted by in place of the words: the number or the time behind them.
        fn sort_by(value: impl Into<SortBy>) => sort_by = Some(value.into());
    }
}

impl<T: Into<OptionalLabel>> From<T> for DataCell {
    fn from(words: T) -> DataCell {
        DataCell::new(words)
    }
}

/// What a [`DataTable`] knows of a row beside its nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DataRow {
    values: Vec<Option<SortBy>>,
    is_group: bool,
}

/// Rows of facts under the heads of their columns. A column is as wide as its widest cell and gets its share
/// of what is left, unless the page says how wide the columns are ([`DataColumn::wide`]); a table wider than its
/// page scrolls sideways.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DataTable {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub columns: Vec<DataColumn>,
    pub footer: Option<ChoiceLabel>,
    pub is_dense: bool,
    is_selectable: bool,
    rows: Vec<DataRow>,
    /// The nodes of its places, a [`Stack`] for each: [`TITLE`], [`ACTIONS`], [`FOOTER`], then the cells row
    /// by row.
    places: Vec<Node>,
}

const TITLE: usize = 0;
const ACTIONS: usize = 1;
const FOOTER: usize = 2;
const CELLS: usize = 3;

/// The room at both sides of a cell.
const SIDE: f32 = 12.0;

/// The size of the mark by which a head tells how the rows are sorted, and the room between it and the words.
const MARK: f32 = 12.0;
const MARK_GAP: f32 = 2.0;

impl DataTable {
    /// `label` is read.
    pub fn new(
        key: impl Into<NodeKey>,
        label: impl Into<ChoiceLabel>,
        columns: impl IntoIterator<Item = DataColumn>,
    ) -> DataTable {
        let key = key.into();
        let places = (0..CELLS).map(|at| Stack::row(format!("{key}:place{at}")).into()).collect();
        let (label, columns) = (label.into(), columns.into_iter().collect());
        let (footer, rows) = (None, Vec::new());
        DataTable { key, label, columns, footer, is_dense: false, is_selectable: false, rows, places }
    }

    /// A selection goes over the words of its cells, which are copied with a tab between them.
    pub(super) fn selectable(mut self) -> DataTable {
        self.is_selectable = true;
        self
    }

    with! {
        /// What is said under the rows, at the left.
        fn footer(words: impl Into<OptionalLabel>) => footer = words.into().0;
        /// Rows of 34 points instead of 40.
        fn dense() => is_dense = true;
    }

    /// One more row: a cell for each column.
    #[must_use]
    pub fn row<T: Into<DataCell>>(self, cells: impl IntoIterator<Item = T>) -> DataTable {
        self.with_row(cells, false)
    }

    /// A row that names the ones after it.
    #[must_use]
    pub fn group<T: Into<DataCell>>(self, cells: impl IntoIterator<Item = T>) -> DataTable {
        self.with_row(cells, true)
    }

    fn with_row<T: Into<DataCell>>(mut self, cells: impl IntoIterator<Item = T>, is_group: bool) -> DataTable {
        let line = item_key(&self.key, self.rows.len());
        let mut cells = cells.into_iter().map(Into::into);
        let mut values = Vec::with_capacity(self.columns.len());
        for (at, column) in self.columns.iter().enumerate() {
            let cell = cells.next().unwrap_or_default();
            let ink = if column.is_muted { Ink::Muted } else { Ink::Primary };
            let words = cell.words.filter(|words| !matches!(words, ChoiceLabel::Text(words) if words.is_empty()));
            let words = words.map(|words| {
                let words = Text::new(format!("{line}:words{at}"), words).ink(ink).one_line();
                if column.is_tabular { words.digits().into() } else { words.into() }
            });
            let nodes = words.into_iter().chain(cell.nodes).collect();
            self.places.push(Stack::row(format!("{line}:cell{at}")).children(nodes).into());
            values.push(cell.sort_by);
        }
        self.rows.push(DataRow { values, is_group });
        self
    }

    fn put(mut self, at: usize, nodes: Vec<Node>) -> DataTable {
        self.places[at] = Stack::row(format!("{}:place{at}", self.key)).children(nodes).into();
        self
    }

    /// Before the rows: their name, a search field, a choice for all of them.
    #[must_use]
    pub fn title(self, nodes: Vec<Node>) -> DataTable {
        self.put(TITLE, nodes)
    }

    /// The buttons at the right of the title.
    #[must_use]
    pub fn actions(self, nodes: Vec<Node>) -> DataTable {
        self.put(ACTIONS, nodes)
    }

    /// The buttons at the right under the rows.
    #[must_use]
    pub fn footer_actions(self, nodes: Vec<Node>) -> DataTable {
        self.put(FOOTER, nodes)
    }

    fn cell(&self, row: usize, column: usize) -> &Node {
        &self.places[CELLS + row * self.columns.len() + column]
    }

    /// What the row is sorted by in a column: the value the page gave, or the words that are shown.
    fn value(&self, draw: &Draw<'_>, row: usize, column: usize) -> Option<SortBy> {
        self.rows[row].values[column].clone().or_else(|| {
            let words = draw.say(&<&Text>::try_from(self.cell(row, column).children().first()?).ok()?.words);
            (!words.is_empty()).then_some(SortBy::Words(words))
        })
    }

    /// The rows as they are shown.
    fn order(&self, draw: &Draw<'_>, sorted: Option<(usize, bool)>) -> Vec<usize> {
        let rows = 0..self.rows.len();
        match sorted.filter(|(column, _)| *column < self.columns.len()) {
            Some((column, is_down)) => {
                order_of(&rows.map(|row| self.value(draw, row, column)).collect::<Vec<_>>(), is_down)
            }
            None => rows.collect(),
        }
    }

    /// Whether the page says how wide the columns are.
    fn is_set(&self) -> bool {
        self.columns.iter().any(|column| column.width.is_some())
    }

    /// Whether a column takes what the others leave, however long its words are.
    fn takes_the_rest(&self, column: usize) -> bool {
        self.is_set() && self.columns[column].width.is_none()
    }

    /// How wide a column is without its sides: as its widest cell, and not less than the page says. What was laid
    /// out is known; words that were not yet are measured, so that they stand at their place in the first frame.
    fn width(&self, draw: &Draw<'_>, column: usize) -> f32 {
        let known = |key: &str, words: String, size, weight, mark| match draw.memory.width_of(key) {
            width if width > 0.0 => width,
            _ => rune::text::measure(&words, &[], draw.style(size, weight), None).0 + mark,
        };
        let facts = &self.columns[column];
        let mark = if facts.is_sortable { MARK + MARK_GAP } else { 0.0 };
        let head = known(&self.head_key(column), draw.say(&facts.label), TextSize::Caption, Weight::Medium, mark);
        let rows = if self.takes_the_rest(column) { 0 } else { self.rows.len() };
        let cells = (0..rows).map(|row| {
            let cell = self.cell(row, column);
            let words = cell.children().first().and_then(|node| <&Text>::try_from(node).ok());
            let said = words.map(|text| draw.say(&text.words)).unwrap_or_default();
            // Digits that are all as wide as one another are as wide as a zero.
            let said = if facts.is_tabular { said.replace(|letter: char| letter.is_ascii_digit(), "0") } else { said };
            known(cell.key(), said, TextSize::Label, Weight::Regular, 0.0)
        });
        let least = self.columns[column].width.map_or(0.0, |points| f32::from(points) - 2.0 * SIDE);
        (cells.fold(head, f32::max).ceil() + 1.0).max(least)
    }

    fn head_key(&self, column: usize) -> String {
        format!("{}:head{column}", self.key)
    }

    /// The head of a column, a button where the rows can be sorted by it.
    fn head(&self, draw: &Draw<'_>, column: usize, sorted: Option<(usize, bool)>) -> El {
        let palette = draw.palette();
        let facts = &self.columns[column];
        let way = sorted.filter(|(sorted, _)| *sorted == column).map(|(_, is_down)| is_down);
        let ink = if way.is_some() { palette.text_primary } else { palette.text_muted };
        let name = draw.say(&facts.label);
        let words = draw.line(name.clone(), TextSize::Caption, Weight::Medium, ink);
        let head = row().key(self.head_key(column)).items_center().gap(MARK_GAP);
        if !facts.is_sortable {
            return head.child(words.selectable(self.is_selectable));
        }
        let mark = match way {
            Some(false) => icon(IconName::ChevronUp, MARK, ink),
            Some(true) => icon(IconName::ChevronDown, MARK, ink),
            None => icon(IconName::ChevronsUpDown, MARK, ink).opacity(0.5),
        };
        let next = match way {
            None => Some((column, false)),
            Some(false) => Some((column, true)),
            Some(true) => None,
        };
        let (memory, key) = (draw.memory.clone(), self.key.to_string());
        let turn = TxHandler::any(move |_| memory.sort(&key, next));
        let head = head.role(Role::Button.aria()).label(name).focusable(true).radius(radius::XS).hover_group_pointer();
        let [words, mark] = [words, mark].map(|part| part.group_color(palette.text_primary.color()));
        let head = if facts.is_end { head.child(mark).child(words) } else { head.child(words).child(mark) };
        ringed(head, palette).press_on_return().on_press(turn)
    }

    fn drawn_row(&self, draw: &Draw<'_>, index: usize, widths: &[f32]) -> El {
        let palette = draw.palette();
        let cells = self.columns.iter().enumerate().map(|(column, facts)| {
            let cell = self.cell(index, column);
            let mut nodes = draw.nodes(cell.children());
            if self.is_selectable && nodes.is_empty() {
                nodes.push(empty_cell(draw.style(TextSize::Label, Weight::Regular)));
            }
            let nodes = nodes.into_iter();
            let nodes = nodes.map(|node| if facts.is_end { node.font_features([(*b"tnum", 1)]) } else { node });
            let nodes = nodes.map(|node| if self.is_selectable { node.selectable(true) } else { node });
            let inner = row().items_center().gap(6.0).children(nodes);
            self.placed(draw, cell.key(), inner, column, widths).key(cell.key()).role("cell")
        });
        let line = row().key(item_key(&self.key, index)).role("row").w_full().items_center().children(cells);
        let line = line.min_h(if self.is_dense { 34.0 } else { 40.0 });
        if self.rows[index].is_group {
            line.fill(palette.subtle_background.color())
        } else {
            soft(line).hover_fill(palette.overlay_hover.color())
        }
    }

    /// `inner` in its column, as wide as the cells above and under it. How wide it is by itself is remembered.
    fn placed(&self, draw: &Draw<'_>, key: &str, inner: El, column: usize, widths: &[f32]) -> El {
        let facts = &self.columns[column];
        let width = widths[column] + 2.0 * SIDE;
        let cell = row().column_index(column + 1).flex_basis(width).px(SIDE).py(3.0).items_center();
        let cell = if facts.is_end { cell.justify_end() } else { cell };
        if self.takes_the_rest(column) {
            // It is as wide as its column and asks for nothing itself, or long words would widen the table.
            let inner = inner.w(0.0).grow(1.0).min_w(0.0);
            return cell.grow(1.0).child(if facts.is_end { inner.justify_end() } else { inner });
        }
        let inner = draw.measured(key, inner);
        // What is left is shared out by how wide the columns are with their sides, as a browser does.
        let cell = if self.is_set() { cell } else { cell.grow(width) };
        cell.child(inner)
    }

    /// A row whose columns stand below each other when the chosen text size leaves too little room side by side.
    fn drawn_stacked_row(&self, draw: &Draw<'_>, index: usize) -> El {
        let palette = draw.palette();
        let cells = self.columns.iter().enumerate().map(|(column, facts)| {
            let cell = self.cell(index, column);
            let mut nodes = draw.nodes(cell.children());
            if self.is_selectable && nodes.is_empty() {
                nodes.push(empty_cell(draw.style(TextSize::Label, Weight::Regular)));
            }
            let nodes = nodes.into_iter();
            let nodes = nodes.map(|node| if facts.is_end { node.font_features([(*b"tnum", 1)]) } else { node });
            let nodes = nodes.map(|node| if self.is_selectable { node.selectable(true) } else { node });
            let inner = row().w(0.0).grow(1.0).min_w(0.0).items_center().gap(6.0).children(nodes);
            let inner = if facts.is_end { inner.justify_end() } else { inner };
            row()
                .key(cell.key())
                .role("cell")
                .column_index(column + 1)
                .w_full()
                .min_w(0.0)
                .px(SIDE)
                .py(2.0)
                .items_center()
                .child(inner)
        });
        let line =
            col().key(item_key(&self.key, index)).role("row").w_full().min_w(0.0).py(6.0).gap(2.0).children(cells);
        if self.rows[index].is_group {
            line.fill(palette.subtle_background.color())
        } else {
            soft(line).hover_fill(palette.overlay_hover.color())
        }
    }
}

impl Part for DataTable {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Table
    }

    fn nodes(&self) -> &[Node] {
        &self.places
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        self.columns.iter().for_each(|column| tell(Fact::Words(Some(&column.label))));
        tell(Fact::Words(self.footer.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let faint = palette.border_faint.color();
        let sorted = draw.memory.sorted(&self.key);
        let widths: Vec<f32> = (0..self.columns.len()).map(|column| self.width(draw, column)).collect();
        let least: f32 = widths.iter().map(|width| width + 2.0 * SIDE).sum();
        let rows_key = format!("{}:rows", self.key);
        let available = draw.memory.width_of(&rows_key);
        let is_stacked =
            self.is_set() && (!draw.has_room_for_columns() || (available > 0.0 && least > available + 0.5));

        let count = self.rows.len();
        let table = if is_stacked {
            let heads = self.columns.iter().enumerate().map(|(column, facts)| {
                let head = self.head(draw, column, sorted).shrink().min_w(0.0);
                let way = sorted.filter(|(sorted, _)| *sorted == column).map(|(_, is_down)| !is_down);
                row()
                    .column_index(column + 1)
                    .max_w_full()
                    .min_w(0.0)
                    .items_center()
                    .role("columnheader")
                    .label(draw.say(&facts.label))
                    .sorted(way)
                    .child(head)
            });
            let heads = wrapping_row()
                .role("row")
                .row_index(1)
                .w_full()
                .min_w(0.0)
                .min_h(32.0)
                .px(SIDE)
                .py(6.0)
                .gap(8.0)
                .children(heads)
                .fill(palette.subtle_background.color())
                .border_sides([0.0, 0.0, 1.0, 0.0], faint);
            let rows = self.order(draw, sorted).into_iter().enumerate().map(|(at, index)| {
                let line = self.drawn_stacked_row(draw, index).row_index(at + 2);
                if at + 1 < count { line.border_sides([0.0, 0.0, 1.0, 0.0], faint) } else { line }
            });
            let table = col().role(Role::Table.aria()).label(draw.say(&self.label)).w_full().min_w(0.0);
            table.row_count(count + 1).column_count(self.columns.len()).child(heads).children(rows)
        } else {
            let heads = self.columns.iter().enumerate().map(|(column, facts)| {
                let head = self.head(draw, column, sorted);
                let head = self.placed(draw, &self.head_key(column), head, column, &widths);
                let way = sorted.filter(|(sorted, _)| *sorted == column).map(|(_, is_down)| !is_down);
                head.role("columnheader").label(draw.say(&facts.label)).sorted(way)
            });
            let heads = row().role("row").row_index(1).w_full().items_center().min_h(32.0).children(heads);
            let heads = heads.fill(palette.subtle_background.color()).border_sides([0.0, 0.0, 1.0, 0.0], faint);
            let rows = self.order(draw, sorted).into_iter().enumerate().map(|(at, index)| {
                let line = self.drawn_row(draw, index, &widths).row_index(at + 2);
                if at + 1 < count { line.border_sides([0.0, 0.0, 1.0, 0.0], faint) } else { line }
            });
            let table = col().role(Role::Table.aria()).label(draw.say(&self.label)).w_full().min_w(least);
            table.row_count(count + 1).column_count(self.columns.len()).child(heads).children(rows)
        };

        let places = [TITLE, ACTIONS, FOOTER].map(|at| self.places[at].children());
        let buttons = |at: usize| {
            (!places[at].is_empty()).then(|| row().items_center().gap(4.0).children(draw.nodes(places[at])))
        };
        let bar = (!places[TITLE].is_empty() || !places[ACTIONS].is_empty()).then(|| {
            let title =
                draw.beside_buttons(wrapping_row().min_w(0.0).gap(8.0)).min_w(0.0).children(draw.in_row(places[TITLE]));
            let bar = wrapping_row().w_full().min_w(0.0).min_h(44.0).gap(8.0).pl(SIDE).pr(8.0).py(6.0);
            bar.border_sides([0.0, 0.0, 1.0, 0.0], faint).child(title).children(buttons(ACTIONS))
        });
        let foot = (self.footer.is_some() || !places[FOOTER].is_empty()).then(|| {
            let words = self.footer.as_ref().map(|words| {
                let words = draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted);
                words.font_features([(*b"tnum", 1)])
            });
            let foot = wrapping_row().key(format!("{}:foot", self.key)).role("none");
            let foot = foot.w_full().min_w(0.0).min_h(40.0).gap(8.0).px(SIDE).py(4.0);
            foot.border_sides([1.0, 0.0, 0.0, 0.0], faint)
                .child(draw.beside_buttons(row().min_w(0.0)).min_w(0.0).children(words))
                .children(buttons(FOOTER))
        });
        // The line has a place of its own around the rows.
        let card =
            col().key(&*self.key).w_full().min_w(0.0).px(1.0).py(1.0).radius(radius::LG).clip_rounded(radius::LG);
        let card = outlined(card.fill(palette.panel_background.color()), palette.border);
        // What scrolls sideways is at least as wide as its place unless it says how wide it is itself.
        let rows = col().key(rows_key.clone()).w_full().min_w(0.0);
        let rows = if is_stacked { rows.child(table) } else { rows.scroll_x().child(col().child(table)) };
        card.children(bar).child(draw.measured(&rows_key, rows)).children(foot)
    }
}
