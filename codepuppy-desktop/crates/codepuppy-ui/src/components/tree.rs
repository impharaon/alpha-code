//! `Tree`: what lies in a folder, and in the folders in it.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use rune::{El, FocusGroupAxis, GrowthSpec, Key, KeyHandler, row};

use super::draw::{Draw, Mark};
use super::item::Chosen;
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, Gate, OptionalLabel, Part, Role, UiIntent};
use crate::icons::{IconName, icon};
use crate::theme::Tone;
use crate::tokens::radius;

/// One line of a [`Tree`]: a file, or a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TreeRow {
    pub label: ChoiceLabel,
    /// In how many folders of the tree it lies.
    pub depth: u16,
    /// Of a folder that opens in place: whether it is open.
    pub is_open: Option<bool>,
    pub mark: Mark,
    pub meta: Option<ChoiceLabel>,
    pub change: Option<(ChoiceLabel, Tone)>,
    pub(crate) gate: Gate,
}

impl TreeRow {
    pub fn new(label: impl Into<ChoiceLabel>) -> TreeRow {
        TreeRow {
            label: label.into(),
            depth: 0,
            is_open: None,
            mark: IconName::File.into(),
            meta: None,
            change: None,
            gate: Gate::default(),
        }
    }

    with! {
        /// In how many folders of the tree it lies: 0 at the top.
        fn depth(folders: u16) => depth = folders;
        /// Another picture than that of a file.
        fn mark(mark: impl Into<Mark>) => mark = mark.into();
        /// What is said about it at the right end: its size.
        fn meta(words: impl Into<OptionalLabel>) => meta = words.into().0;
        /// What became of it, at the right end: 「M」, 「新增」.
        fn change(words: impl Into<ChoiceLabel>, tone: Tone) => change = Some((words.into(), tone));
    }
    gated!();

    /// A folder that shows what is in it under it: whether it does now. The page puts the rows there.
    #[must_use]
    pub fn folder(mut self, is_open: bool) -> TreeRow {
        self.is_open = Some(is_open);
        self.mark = IconName::Folder.into();
        self
    }
}

impl<T: Into<ChoiceLabel>> From<T> for TreeRow {
    fn from(label: T) -> TreeRow {
        TreeRow::new(label)
    }
}

/// The key of the row a tree keyed `key` has for `path`, the names of its folders and its own with `/`
/// between them: the keyboard stays on a file while others come and go.
pub fn tree_row_key(key: &str, path: &str) -> String {
    format!("{key}#{path}")
}

/// Folders and files. One of them is chosen; the arrows go up and down, open and close folders.
///
/// The page gives the rows that are to be seen, as they stand under one another. A press on a row, and an
/// arrow key that opens or closes its folder, arrives as [`UiIntent::Choose`] with the key of the tree and
/// the index of the row. The tree is as high as its rows, and makes those in view of the page around it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Tree {
    pub key: &'static str,
    pub label: ChoiceLabel,
    pub rows: Arc<[TreeRow]>,
    pub chosen: Option<usize>,
    pub is_list: bool,
}

impl Tree {
    /// `label` is read.
    pub fn new<T: Into<TreeRow>>(
        key: &'static str,
        label: impl Into<ChoiceLabel>,
        rows: impl IntoIterator<Item = T>,
        chosen: impl Into<Chosen>,
    ) -> Tree {
        let rows = rows.into_iter().map(Into::into).collect();
        Tree { key, label: label.into(), rows, chosen: chosen.into().0, is_list: false }
    }

    with! {
        /// The files of one folder: rows of 32 points instead of 26, and what is said about them in a column.
        fn list() => is_list = true;
    }

    /// Where every row is among the others.
    fn places(&self) -> Vec<TreePlace> {
        let mut places: Vec<TreePlace> = Vec::with_capacity(self.rows.len());
        let mut taken = BTreeSet::new();
        // The folders a row lies in, and how many rows each has so far. The first is the tree itself.
        let mut around: Vec<(Option<usize>, usize)> = vec![(None, 0)];
        for (index, row) in self.rows.iter().enumerate() {
            around.truncate(usize::from(row.depth) + 1);
            let depth = around.len() - 1;
            let (parent, position) = {
                let (parent, count) = &mut around[depth];
                *count += 1;
                (*parent, *count)
            };
            let name = match &row.label {
                ChoiceLabel::Message(message) => message,
                ChoiceLabel::Text(text) => text.as_str(),
            };
            let mut key = match parent {
                Some(parent) => format!("{}/{name}", places[parent].key),
                None => tree_row_key(self.key, name),
            };
            if !taken.insert(key.clone()) {
                key = format!("{key}#{index}");
            }
            places.push(TreePlace { key, parent, position, count: 0 });
            around.push((Some(index), 0));
        }
        // How many there are in the folder of each, known once they have all been seen.
        let mut counts = std::collections::BTreeMap::new();
        for place in &places {
            counts.insert(place.parent, place.position);
        }
        for place in &mut places {
            place.count = counts.get(&place.parent).copied().unwrap_or_default();
        }
        places
    }
}

/// Where a row is.
struct TreePlace {
    key: String,
    /// The folder it lies in.
    parent: Option<usize>,
    /// The how manyth of how many it is in there.
    position: usize,
    count: usize,
}

/// What the rows of a drawn tree share.
struct Shown {
    key: &'static str,
    rows: Arc<[TreeRow]>,
    places: Vec<TreePlace>,
    chosen: Option<usize>,
    is_list: bool,
}

impl Shown {
    /// The key of the next row under the one at `index` that can be reached.
    fn under(&self, index: usize) -> Option<&str> {
        let next = self.rows.iter().enumerate().skip(index + 1).find(|(_, row)| row.gate.is_enabled);
        next.map(|(next, _)| self.places[next].key.as_str())
    }

    fn row(self: &Rc<Self>, draw: &Draw<'_>, index: usize) -> El {
        let palette = draw.palette();
        let (shown, place) = (&self.rows[index], &self.places[index]);
        let is_usable = shown.gate.is_usable();
        let is_chosen = self.chosen == Some(index);
        let name = draw.say(&shown.label);
        let ink = if is_usable { palette.text_primary } else { palette.text_disabled };
        let quiet = if shown.is_open.is_some() { palette.text_secondary } else { palette.text_muted };
        let twisty = shown.is_open.map(|is_open| {
            icon(if is_open { IconName::ChevronDown } else { IconName::ChevronRight }, 12.0, palette.text_muted)
        });
        let words = draw.line(name.clone(), TextSize::Label, Weight::Regular, ink).help_when_truncated(name.clone());
        let change = shown.change.as_ref().map(|(words, tone)| (draw.say(words), palette.tone(*tone).on_surface));
        let meta = shown.meta.as_ref().map(|words| draw.say(words));
        let said: Vec<&str> =
            [change.as_ref().map(|(words, _)| words.as_str()), meta.as_deref()].into_iter().flatten().collect();
        let said = said.join(" ");

        let mut line = row()
            .role(Role::TreeItem.aria())
            .label(name)
            .level(u32::from(shown.depth) + 1)
            .position_in_set(place.position, place.count)
            .focusable(true)
            .focus_selected(is_chosen)
            .w_full()
            .min_h(if self.is_list { 32.0 } else { 26.0 })
            .items_center()
            .gap(6.0)
            .pl(8.0 + 16.0 * f32::from(shown.depth))
            .pr(8.0)
            .radius(radius::SM)
            .focus_ring(1.5, -1.5, palette.focus_ring.color())
            .child(row().w(16.0).justify_center().children(twisty))
            .child(draw.mark(&shown.mark, 14.0, quiet))
            .child(words.grow(1.0));
        if !said.is_empty() {
            line = line.description(said);
        }
        if let Some((words, ink)) = change {
            line = line.child(draw.label(words, TextSize::Micro, Weight::Strong, ink).nowrap());
        }
        if let Some(words) = meta {
            // Sizes stand digit under digit, in a list in a column of their own.
            let words = draw.label(words, TextSize::Caption, Weight::Regular, palette.text_muted).nowrap();
            let words = words.font_features([(*b"tnum", 1)]);
            let column = 64.0 * draw.style(TextSize::Caption, Weight::Regular).size / TextSize::Caption.design();
            line = line.child(if self.is_list { row().w(column).justify_end().child(words) } else { words });
        }
        if let Some(is_open) = shown.is_open {
            line = line.expanded(is_open);
        }
        let choose = UiIntent::Choose { listbox: self.key, index };
        let line = if is_chosen { line.fill(palette.overlay_selected.color()) } else { line };
        let line = match &shown.gate.reason {
            Some(reason) => line.aria_disabled(true).help(draw.say(reason)),
            None if !is_usable => return line.disabled(true),
            None if is_chosen => line.press_on_return().on_press(draw.press(choose)),
            None => line.hover_fill(palette.overlay_hover.color()).press_on_return().on_press(draw.press(choose)),
        };

        // To the right a folder opens, to the left it closes. Where there is nothing to open the arrow goes on
        // to the next row, and where there is nothing to close to the folder the row lies in.
        let (tree, send) = (Rc::clone(self), Rc::clone(&draw.send));
        line.on_key_handler(KeyHandler::from_erased(move |state, event, tx| {
            let is_right = match event.key {
                Key::Right => true,
                Key::Left => false,
                _ => return false,
            };
            if !event.mods.is_empty() {
                return false;
            }
            let shown = &tree.rows[index];
            if shown.gate.is_usable() && shown.is_open == Some(!is_right) {
                send(state, choose);
                return true;
            }
            let next =
                if is_right { tree.under(index) } else { tree.places[index].parent.map(|at| &*tree.places[at].key) };
            if let Some(next) = next {
                tx.focus(next, true);
            }
            true
        }))
    }
}

impl Part for Tree {
    fn key(&self) -> &str {
        self.key
    }

    fn role(&self) -> Role {
        Role::Tree
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        for row in self.rows.iter() {
            tell(Fact::Words(Some(&row.label)));
            tell(Fact::Words(row.meta.as_ref()));
            tell(Fact::Words(row.change.as_ref().map(|(words, _)| words)));
            row.gate.facts(tell);
        }
        tell(Fact::Sends(Some(UiIntent::Choose { listbox: self.key, index: 0 })));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let shown = Rc::new(Shown {
            key: self.key,
            rows: Arc::clone(&self.rows),
            places: self.places(),
            chosen: self.chosen,
            is_list: self.is_list,
        });
        let (keys, names) = (Rc::clone(&shown), Rc::clone(&shown));
        let (catalog, later) = (*draw.catalog, draw.later());
        let list = rune::col()
            .key(self.key)
            .role(Role::Tree.aria())
            .label(draw.say(&self.label))
            .w_full()
            // Tab comes back to the row that had the keyboard, or to the chosen one.
            .focus_group()
            .focus_group_axis(FocusGroupAxis::Vertical)
            .focus_group_memory(true)
            .growth(GrowthSpec::default())
            .virtual_rows_erased(
                self.rows.len(),
                if self.is_list { 32.0 } else { 26.0 },
                move |_, index| Cow::Owned(keys.places[index].key.clone()),
                move |_, index| later.draw(|draw| shown.row(draw, index)),
            )
            .virtual_row_labels_erased(move |_, index| match &names.rows[index].label {
                ChoiceLabel::Message(message) => Cow::Owned(catalog.text_or_key(message).to_owned()),
                ChoiceLabel::Text(text) => Cow::Owned(text.clone()),
            });
        if self.is_list { list.pt(4.0).pr(4.0).pb(8.0).pl(8.0) } else { list }
    }
}
