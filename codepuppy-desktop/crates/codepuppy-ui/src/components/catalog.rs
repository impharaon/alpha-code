//! `CatalogCard` and `DirectoryRow`: things to pick from. `EntityDetailHeader`, `KeyValueCard` and
//! `KeyValueList`: the page of one of them.

use std::fmt;
use std::slice;
use std::sync::Arc;

use rune::{El, GridTrack, GrowthSpec, col, row};

use super::draw::{Draw, outlined, soft, wrapping_row};
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, Node, NodeKey, OptionalLabel, Part, Places, Role, Stack, UiIntent};
use crate::theme::Swatch;
use crate::tokens::{focus, leading, radius};

/// How high a [`DirectoryRow`] is, or higher.
const ROW: f32 = 64.0;

/// Rows of a long list: how many there are, and each of them once it comes into view.
#[derive(Clone)]
pub struct Rows {
    count: usize,
    make: Arc<dyn Fn(usize) -> Node + Send + Sync>,
}

impl Rows {
    /// `make` is asked for the row at each place that is in view.
    pub fn new(count: usize, make: impl Fn(usize) -> Node + Send + Sync + 'static) -> Rows {
        Rows { count, make: Arc::new(make) }
    }
}

impl fmt::Debug for Rows {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("Rows").field("count", &self.count).finish_non_exhaustive()
    }
}

impl PartialEq for Rows {
    fn eq(&self, other: &Rows) -> bool {
        self.count == other.count && Arc::ptr_eq(&self.make, &other.make)
    }
}

impl Eq for Rows {}

/// Things to pick from in two columns, each a [`DirectoryRow`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CatalogCard {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub children: Vec<Node>,
    /// In place of children, for a list that may have thousands of them.
    pub rows: Option<Rows>,
    pub is_one_column: bool,
}

impl CatalogCard {
    /// `label` is the name of the list, for a reader.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, children: Vec<Node>) -> CatalogCard {
        CatalogCard { key: key.into(), label: label.into(), children, rows: None, is_one_column: false }
    }

    /// One with a [`DirectoryRow`] for each of `rows`.
    pub fn of_rows(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, rows: Rows) -> CatalogCard {
        CatalogCard { rows: Some(rows), ..CatalogCard::new(key, label, Vec::new()) }
    }

    with! {
        /// One under another instead of in two columns.
        fn one_column() => is_one_column = true;
    }
}

impl Part for CatalogCard {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::List
    }

    fn nodes(&self) -> &[Node] {
        &self.children
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let columns = if self.is_one_column || !draw.has_room_for_columns() { 1 } else { 2 };
        let line = move || match columns {
            1 => col(),
            columns => col().grid_columns(&vec![GridTrack::new(0.0, 1.0); columns]).gaps(0.0, 32.0),
        };
        let named = |list: El| list.key(&*self.key).role(Role::List.aria()).label(draw.say(&self.label));
        let Some(Rows { count, make }) = self.rows.clone() else {
            return named(line()).children(draw.nodes(&self.children));
        };
        let (key, later) = (self.key.clone(), draw.later());
        named(col()).w_full().growth(GrowthSpec::default()).virtual_rows_erased_key_with(
            count.div_ceil(columns),
            ROW,
            move |_, at, emit| emit(&format!("{key}:{at}")),
            move |_, at| {
                let places = (at * columns..count).take(columns);
                later.draw(|draw| {
                    line().w_full().children(places.flat_map(|at| {
                        let made = draw.nodes(slice::from_ref(&make(at)));
                        made.into_iter().map(move |row| row.position_in_set(at + 1, count))
                    }))
                })
            },
        )
    }
}

/// The key of what opens the [`DirectoryRow`] keyed `key`.
pub fn open_key(key: &str) -> String {
    format!("{key}:open")
}

/// One thing in a [`CatalogCard`]. The whole row opens it, and the buttons at its end are pressed by
/// themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DirectoryRow {
    pub key: NodeKey,
    pub name: ChoiceLabel,
    pub description: Option<ChoiceLabel>,
    pub open: Option<UiIntent>,
    pub is_dimmed: bool,
    pub is_in_trouble: bool,
    pub places: Places<4>,
}

impl DirectoryRow {
    pub fn new(key: impl Into<NodeKey>, name: impl Into<ChoiceLabel>) -> DirectoryRow {
        let key = key.into();
        let places = Places::new(&key);
        let name = name.into();
        DirectoryRow { key, name, description: None, open: None, is_dimmed: false, is_in_trouble: false, places }
    }

    with! {
        /// What it is, on one line under the name.
        fn description(words: impl Into<OptionalLabel>) => description = words.into().0;
        /// What a press on the row sends.
        fn open(intent: impl Into<UiIntent>) => open = Some(intent.into());
        /// It is out of use: its name steps back.
        fn dimmed(is_dimmed: bool) => is_dimmed = is_dimmed;
        /// The line under the name says what is wrong with it, and stands out from that of the others.
        fn in_trouble(is_in_trouble: bool) => is_in_trouble = is_in_trouble;
    }
    places! {
        /// The picture before the name, mostly a framed [`Glyph`](super::Glyph).
        fn lead => 0;
        /// Badges after the name.
        fn badge => 1;
        /// How it is doing, before the buttons.
        fn meta => 2;
        /// The buttons at its end.
        fn actions => 3;
    }
}

impl Part for DirectoryRow {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::ListItem
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.name)));
        tell(Fact::Words(self.description.as_ref()));
        tell(Fact::Sends(self.open));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let name = draw.say(&self.name);
        let color = if self.is_dimmed { palette.text_muted } else { palette.text_primary };
        // It gives way to the badges after it, which are never drawn over it.
        let title = draw.line(name.clone(), TextSize::Label, Weight::Medium, color).help_when_truncated(name.clone());
        // Full-width brackets take half their place, as in the released client (`extension-hub.css`).
        let title = title.font_features([(*b"halt", 1)]);
        let title = row().items_center().gap(6.0).child(title).children(draw.nodes(self.places.at(1)));
        let description = self.description.as_ref().map(|words| draw.say(words));
        let line = description.clone().map(|words| {
            let ink = if self.is_in_trouble { palette.text_secondary } else { palette.text_muted };
            let line = draw.line(words.clone(), TextSize::Small, Weight::Regular, ink);
            line.mt(2.0).help_when_truncated(words)
        });
        let words = col().grow(1.0).shrink().child(title).children(line);
        // The name and what is before it are one button: the only thing of the row a reader presses to open it.
        let mut front = row().grow(1.0).shrink().items_center().gap(12.0).children(draw.nodes(self.places.at(0)));
        front = front.child(words);
        let line = row()
            .key(&*self.key)
            .role(Role::ListItem.aria())
            .items_center()
            .gap(12.0)
            .min_h(ROW)
            .px(8.0)
            .py(10.0)
            .mx(-8.0)
            .radius(radius::MD);
        let line = match self.open {
            Some(open) => {
                let key = open_key(&self.key);
                front = front.key(&*key).role(Role::Button.aria()).label(name).focusable(true).no_focus_ring();
                if let Some(description) = description {
                    front = front.description(description);
                }
                front = front.press_on_return().on_press(draw.press(open));
                soft(line)
                    .hover_fill(palette.overlay_hover.color())
                    .focus_ring_for(key, focus::WIDTH, focus::GAP, palette.focus_ring.color())
                    .on_press(draw.press(open))
            }
            None => line.label(name),
        };
        line.child(front).children(draw.nodes(self.places.at(2))).children(draw.nodes(self.places.at(3)))
    }
}

/// The head of the page of one thing: its picture, its name, how it is doing and what can be done with it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EntityDetailHeader {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    pub places: Places<4>,
}

impl EntityDetailHeader {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>) -> EntityDetailHeader {
        let key = key.into();
        let places = Places::new(&key);
        EntityDetailHeader { key, title: title.into(), places }
    }

    places! {
        /// The picture before the name, mostly a framed [`Glyph`](super::Glyph).
        fn lead => 0;
        /// Badges after the name.
        fn badge => 1;
        /// What is said about it on the line under the name: small, muted [`Text`](super::Text)s.
        fn meta => 2;
        /// The buttons at the right.
        fn actions => 3;
    }
}

impl Part for EntityDetailHeader {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let title = draw.heading(&self.title, TextSize::Heading, 2);
        let badges = draw.nodes(self.places.at(1));
        let title = row().min_h(31.0).items_center().gap(10.0).flex_wrap().child(title).children(badges);
        let meta = self.places.at(2);
        let meta = (!meta.is_empty())
            .then(|| row().mt(4.0).items_center().gaps(4.0, 12.0).flex_wrap().children(draw.nodes(meta)));
        let words = draw.beside_buttons(col()).child(title).children(meta);
        let actions = row().items_center().gap(8.0).flex_wrap().max_w_full();
        let line = wrapping_row().grow(1.0).shrink().gap(16.0).child(words);
        let line = line.child(actions.children(draw.nodes(self.places.at(3))));
        row().key(&*self.key).items_center().gap(16.0).children(draw.nodes(self.places.at(0))).child(line)
    }
}

/// What is called what: a list of names and values. Beside its words a value may have nodes of the page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyValues {
    pub labels: Vec<ChoiceLabel>,
    pub values: Vec<Option<ChoiceLabel>>,
    /// The nodes after the words of each value, a [`Stack`] for each.
    pub nodes: Vec<Node>,
}

impl KeyValues {
    fn push(&mut self, key: &str, label: ChoiceLabel, value: Option<ChoiceLabel>, nodes: Vec<Node>) {
        let at = self.labels.len();
        self.labels.push(label);
        self.values.push(value);
        self.nodes.push(Stack::row(format!("{key}:value{at}")).children(nodes).into());
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        self.labels.iter().for_each(|label| tell(Fact::Words(Some(label))));
        self.values.iter().for_each(|value| tell(Fact::Words(value.as_ref())));
    }

    /// Every name with its value as they are drawn: the words by `words`, and the nodes after them.
    fn drawn(&self, draw: &Draw<'_>, words: impl Fn(String) -> El) -> Vec<(String, Vec<El>)> {
        let values = self.values.iter().zip(&self.nodes).map(|(value, nodes)| {
            let value = value.as_ref().map(|value| words(draw.say(value)).font_features([(*b"tnum", 1)]));
            value.into_iter().chain(draw.nodes(nodes.children())).collect()
        });
        self.labels.iter().map(|label| draw.say(label)).zip(values).collect()
    }
}

macro_rules! key_values {
    () => {
        /// One more name with its value.
        #[must_use]
        pub fn item(self, label: impl Into<ChoiceLabel>, value: impl Into<ChoiceLabel>) -> Self {
            self.item_with(label, value.into(), Vec::new())
        }

        /// One more name, with nodes of the page after the words of its value, or without words.
        #[must_use]
        pub fn item_with(
            mut self,
            label: impl Into<ChoiceLabel>,
            value: impl Into<OptionalLabel>,
            nodes: Vec<Node>,
        ) -> Self {
            self.items.push(&self.key, label.into(), value.into().0, nodes);
            self
        }
    };
}

/// Three or four numbers that matter, side by side on a card.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeyValueCard {
    pub key: NodeKey,
    pub items: KeyValues,
    pub columns: Option<u16>,
}

impl KeyValueCard {
    pub fn new(key: impl Into<NodeKey>) -> KeyValueCard {
        KeyValueCard { key: key.into(), items: KeyValues::default(), columns: None }
    }

    key_values!();
    with! {
        /// So many beside each other: all of them unless given.
        fn columns(count: u16) => columns = Some(count.max(1));
    }
}

impl Part for KeyValueCard {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.items.nodes
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.items.nodes
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        self.items.facts(tell);
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let count = self.columns.map_or(self.items.labels.len(), usize::from);
        let count = if draw.has_room_for_columns() { count.max(1) } else { 1 };
        let one_line = |words: String| {
            let line = draw.words(words.clone(), TextSize::Label, Weight::Medium, palette.text_primary);
            line.truncate().help_when_truncated(words)
        };
        let cells = self.items.drawn(draw, one_line).into_iter().enumerate().map(|(index, (label, value))| {
            let label = draw.words(label, TextSize::Caption, Weight::Regular, palette.text_muted).mb(4.0);
            let cell = col().px(16.0).py(12.0).child(label).child(row().items_center().gap(6.0).children(value));
            // A line before every one but the first of a line, and over every line but the first.
            let [above, before] = [index >= count, index % count != 0].map(|is| if is { 1.0 } else { 0.0 });
            cell.border_sides([above, 0.0, 0.0, before], palette.border_faint.color())
        });
        let card = col().grid_columns(&vec![GridTrack::new(0.0, 1.0); count]).children(cells);
        let card = card.radius(radius::LG).clip_rounded(radius::LG).fill(palette.panel_background.color());
        outlined(card, palette.border).key(&*self.key)
    }
}

/// Names with their values, one under another: what a page says of a thing.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeyValueList {
    pub key: NodeKey,
    pub items: KeyValues,
    pub is_framed: bool,
}

impl KeyValueList {
    pub fn new(key: impl Into<NodeKey>) -> KeyValueList {
        KeyValueList { key: key.into(), items: KeyValues::default(), is_framed: false }
    }

    key_values!();
    with! {
        /// In a frame of its own with the values at the right: in a panel.
        fn framed() => is_framed = true;
    }
}

impl Part for KeyValueList {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.items.nodes
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.items.nodes
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        self.items.facts(tell);
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let (size, strong) =
            if self.is_framed { (TextSize::Small, Weight::Medium) } else { (TextSize::Label, Weight::Regular) };
        let words = |words: String, weight: Weight, ink: Swatch| {
            let style = draw.style(size, weight);
            draw.words(words, size, weight, ink).font(style.lh(style.size * leading::NORMAL))
        };
        let items = self.items.drawn(draw, |value| words(value, strong, palette.text_primary));
        let cells = items.into_iter().flat_map(|(label, value)| {
            let value = row().items_center().gap(6.0).flex_wrap().children(value);
            let value = if self.is_framed { value.justify_end() } else { value };
            [words(label, Weight::Regular, palette.text_muted), value]
        });
        let list = col().key(&*self.key);
        let list = if self.is_framed {
            let list = list.w_full().px(12.0).py(10.0).radius(radius::MD).fill(palette.panel_background.color());
            outlined(list, palette.border).items_center()
        } else {
            list
        };
        if !draw.has_room_for_columns() {
            return list.gap(8.0).children(cells);
        }
        // The names are as wide as the longest of them, up to a third of a page.
        let names = GridTrack::fit_content(draw.theme.typography.body * 20.0);
        let between = if self.is_framed { 12.0 } else { 24.0 };
        list.grid_columns(&[names, GridTrack::new(0.0, 1.0)]).gaps(8.0, between).children(cells)
    }
}
