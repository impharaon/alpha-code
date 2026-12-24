//! One of several things to choose from: an option, a tab, a segment, a radio button.

use rune::El;

use super::draw::{Draw, Mark};
use super::{ChoiceLabel, Fact, Gate, NodeKey, OptionalLabel, UiIntent};
use crate::icons::IconName;
use crate::render::list_item_key;
use crate::theme::Swatch;

/// One of several things to choose from. The controls over a choice take a list of them, made from words
/// (`Message`, `String`) or with [`Item::new`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Item {
    pub label: ChoiceLabel,
    /// What is said about it: under a radio button, at the end of an option.
    pub detail: Option<ChoiceLabel>,
    pub mark: Option<Mark>,
    /// How many there are: on a tab, in a segment.
    pub count: Option<usize>,
    /// Something runs in it: a dot on a tab.
    pub is_running: bool,
    /// What the button that closes a tab sends.
    pub close: Option<UiIntent>,
    /// The key of a tab, in place of `list#index`.
    pub(crate) key: Option<String>,
    pub(crate) gate: Gate,
}

impl Item {
    pub fn new(label: impl Into<ChoiceLabel>) -> Item {
        Item {
            label: label.into(),
            detail: None,
            mark: None,
            count: None,
            is_running: false,
            close: None,
            key: None,
            gate: Gate::default(),
        }
    }

    with! {
        /// What is said about it: under a radio button, at the end of an option.
        fn detail(words: impl Into<OptionalLabel>) => detail = words.into().0;
        fn icon(name: IconName) => mark = Some(name.into());
        /// The mark of a product, a vendor, a picture.
        fn mark(mark: impl Into<Mark>) => mark = Some(mark.into());
        /// How many there are: on a tab, in a segment.
        fn count(count: usize) => count = Some(count);
        /// Something runs in it: a dot on a tab.
        fn running(is_running: bool) => is_running = is_running;
        /// A tab gets a button that closes it and sends this.
        fn closes(intent: impl Into<UiIntent>) => close = Some(intent.into());
        /// The key of a tab, in place of `list#index`: it stays the same while others come and go.
        fn keyed(key: impl Into<String>) => key = Some(key.into());
    }
    gated!();

    /// Its key, at `index` of the list `list`.
    pub(crate) fn key_in(&self, list: &str, index: usize) -> String {
        self.key.clone().unwrap_or_else(|| item_key(list, index))
    }

    pub(crate) fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(self.detail.as_ref()));
        self.gate.facts(tell);
        tell(Fact::Sends(self.close));
    }

    /// The mark as large as it stands before words: 16 points for a product or a vendor, 14 for an icon.
    pub(crate) fn lead(&self, draw: &Draw<'_>, ink: Swatch) -> Option<El> {
        self.mark.as_ref().map(|mark| draw.mark(mark, if matches!(mark, Mark::Icon(_)) { 14.0 } else { 16.0 }, ink))
    }
}

impl<T: Into<ChoiceLabel>> From<T> for Item {
    fn from(label: T) -> Item {
        Item::new(label)
    }
}

/// The key of a control over a choice: the static key of its list, or `(list, row)` for the control that
/// every row of a longer list has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListKey {
    pub(crate) list: &'static str,
    row: usize,
    key: NodeKey,
}

impl From<&'static str> for ListKey {
    fn from(list: &'static str) -> ListKey {
        ListKey { list, row: 0, key: list.into() }
    }
}

impl From<(&'static str, usize)> for ListKey {
    /// The key is `list#row`, and the choice at `index` of `count` arrives as `row * count + index`.
    fn from((list, row): (&'static str, usize)) -> ListKey {
        ListKey { list, row, key: list_item_key(list, row).into() }
    }
}

impl ListKey {
    pub fn as_str(&self) -> &str {
        &self.key
    }

    /// What choosing the item at `index` of `count` sends.
    pub(crate) fn choice(&self, index: usize, count: usize) -> UiIntent {
        let index = self.row.saturating_mul(count).saturating_add(index);
        UiIntent::Choose { listbox: self.list, index }
    }
}

/// Which of the items is chosen: an index, or none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Chosen(pub(crate) Option<usize>);

impl From<usize> for Chosen {
    fn from(index: usize) -> Chosen {
        Chosen(Some(index))
    }
}

impl From<Option<usize>> for Chosen {
    fn from(index: Option<usize>) -> Chosen {
        Chosen(index)
    }
}

/// The items a control over a choice has, from words or items.
pub(crate) fn items<T: Into<Item>>(items: impl IntoIterator<Item = T>) -> Vec<Item> {
    items.into_iter().map(Into::into).collect()
}

/// The key of the item at `index` of the list `key`.
pub(crate) fn item_key(key: &str, index: usize) -> String {
    list_item_key(key, index)
}

/// The item Tab enters the list `key` at: the chosen one, if it can be reached.
pub(crate) fn entry_key(key: &str, items: &[Item], chosen: Option<usize>) -> Option<String> {
    let index = chosen?;
    items.get(index).filter(|item| item.gate.is_enabled).map(|item| item.key_in(key, index))
}
