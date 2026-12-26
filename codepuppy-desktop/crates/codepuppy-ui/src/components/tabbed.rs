//! `TabbedPage` and `TerminalTabs`: what fills the right rail. The tabs stay at the top, and what is chosen
//! has the height under them.

use rune::{Beat, El, FocusGroupAxis, Key, KeyHandler, LoopSpec, Mods, ScrollSpec, Sequence, TxHandler, col, el, row};

use super::draw::{Draw, around, outlined, raised, ringed};
use super::item::{Chosen, Item, ListKey, entry_key, item_key, items};
use super::layout::{TextSize, Weight};
use super::tabs::{Tabs, close_key};
use super::{ChoiceLabel, Fact, IconButton, Node, NodeKey, Part, Places, Role};
use crate::frame::viewport_key;
use crate::icons::{IconName, icon};
use crate::theme::Swatch;
use crate::tokens::radius;

/// [`Tabs`] over the panel of the chosen one. It fills the height it is given: the tabs stay where they are,
/// and the panel has the rest.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TabbedPage {
    pub key: NodeKey,
    /// What the panel is called, as its tab is.
    pub label: ChoiceLabel,
    pub is_scrolling: bool,
    pub is_subtle: bool,
    pub places: Places<2>,
}

impl TabbedPage {
    /// `label` is read: the name of the chosen tab.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, tabs: Tabs) -> TabbedPage {
        let key = key.into();
        let mut places = Places::new(&key);
        places.put(0, vec![tabs.into()]);
        TabbedPage { key, label: label.into(), is_scrolling: false, is_subtle: false, places }
    }

    with! {
        /// What is higher than the panel scrolls in it; without this it is given the height of the panel.
        fn scrolls() => is_scrolling = true;
        /// The panel has a grey ground, for what stands on it in a frame of its own.
        fn subtle() => is_subtle = true;
    }
    places! {
        /// What the panel shows.
        fn children => 1;
    }
}

/// The key of the panel of the [`TabbedPage`] keyed `key`.
pub fn panel_key(key: &str) -> String {
    format!("{key}:panel")
}

impl Part for TabbedPage {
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
        tell(Fact::Words(Some(&self.label)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let panel = col().key(panel_key(&self.key)).role(Role::TabPanel.aria()).label(draw.say(&self.label));
        let panel = panel.w_full().grow(1.0).min_h(0.0);
        let ground = draw.palette().subtle_background.color();
        let panel = if self.is_subtle { panel.fill(ground) } else { panel };
        let shown = draw.in_column(self.places.at(1));
        let panel = if self.is_scrolling {
            // Another page begins at its top again.
            let chosen = self.places.at(1).first().map(Node::key).unwrap_or_default();
            let viewport = col().key(viewport_key(&self.key, chosen)).w_full().grow(1.0).min_h(0.0);
            panel.child(viewport.scroll(ScrollSpec::default()).child(col().w_full().children(shown)))
        } else {
            panel.children(shown)
        };
        let tabs = row().w_full().shrink_by(0.0).children(draw.in_column(self.places.at(0)));
        col().key(&*self.key).role(Role::Group.aria()).w_full().grow(1.0).min_h(0.0).child(tabs).child(panel)
    }
}

/// A dot that swells and fades while a program runs.
const PULSE: &[Beat] = &[Beat::new(0.0).opacity(1.0), Beat::new(0.7).opacity(0.35), Beat::new(1.4).opacity(1.0)];

/// The small dot of a terminal, which pulses while its program runs.
pub(crate) fn run_dot(ink: Swatch, is_running: bool) -> El {
    let dot = el().size(6.0, 6.0).radius(3.0).fill(ink.color()).a11y_hidden();
    if is_running { dot.looping(LoopSpec::sequence(Sequence::new(PULSE).repeating())) } else { dot }
}

/// The terminals of a project, and the button that opens one more. What cannot be seen beside each other
/// scrolls sideways.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TerminalTabs {
    pub key: ListKey,
    pub label: ChoiceLabel,
    pub items: Vec<Item>,
    pub chosen: Option<usize>,
    /// The key of what has the keyboard once the last of them is closed.
    pub leaves_to: Option<NodeKey>,
    /// The button after them, in one node.
    add: [Node; 1],
}

impl TerminalTabs {
    /// `label` is read. A choice arrives as [`UiIntent::Choose`](crate::UiIntent::Choose) with `key` and the
    /// index; an item says with [`Item::running`] that it runs and with [`Item::closes`] what closes it: its
    /// button, and Delete or Backspace on the tab. `add` has only room for its icon.
    pub fn new<T: Into<Item>>(
        key: impl Into<ListKey>,
        label: impl Into<ChoiceLabel>,
        terminals: impl IntoIterator<Item = T>,
        chosen: impl Into<Chosen>,
        add: IconButton,
    ) -> TerminalTabs {
        let add = [add.sm().icon_size(15).into()];
        let (key, label, items, chosen) = (key.into(), label.into(), items(terminals), chosen.into().0);
        TerminalTabs { key, label, items, chosen, leaves_to: None, add }
    }

    with! {
        /// What has the keyboard once the last of them is closed: a button of the page without any.
        fn leaves_to(key: impl Into<NodeKey>) => leaves_to = Some(key.into());
    }

    /// Where the keyboard goes when the tab at `index` is closed: to the one after it, else to the one before.
    fn neighbour(&self, index: usize) -> Option<String> {
        match self.items.len() {
            0 | 1 => self.leaves_to.as_deref().map(str::to_owned),
            all => Some(item_key(self.key.as_str(), index.min(all - 2))),
        }
    }
}

impl Part for TerminalTabs {
    fn key(&self) -> &str {
        self.key.as_str()
    }

    fn role(&self) -> Role {
        Role::TabList
    }

    fn nodes(&self) -> &[Node] {
        &self.add
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.add
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        self.items.iter().for_each(|item| item.facts(tell));
        tell(Fact::Sends(Some(self.key.choice(0, self.items.len()))));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let tabs = self.items.iter().enumerate().map(|(index, item)| {
            let is_on = self.chosen == Some(index);
            let ink = if is_on { palette.text_primary } else { palette.text_secondary };
            let name = draw.say(&item.label);
            let words = draw.line(name.clone(), TextSize::Small, Weight::Medium, ink);
            let words = words.help_when_truncated(name.clone()).max_w(140.0);
            // The keyboard goes on to the neighbour: what it was on goes with the tab.
            let closes = item.close.map(|close| {
                let (press, next) = (draw.press(close), self.neighbour(index));
                move || {
                    let (press, next) = (press.clone(), next.clone());
                    TxHandler::from_erased(move |state, tx| {
                        press.call(state, tx);
                        if let Some(next) = &next {
                            tx.focus_when_shown(next.clone(), true);
                        }
                    })
                }
            });
            let open = row()
                .key(item_key(self.key.as_str(), index))
                .role(Role::Tab.aria())
                .label(name.clone())
                .focusable(true)
                .a11y_selected(is_on)
                .position_in_set(index + 1, self.items.len())
                .h_full()
                .items_center()
                .gap(7.0)
                .pl(11.0)
                .pr(3.0)
                .radius(radius::MD)
                .hover_group_pointer()
                .children(item.is_running.then(|| run_dot(palette.success.foreground, true)))
                .child(words)
                .press_on_return()
                .on_press(draw.press(self.key.choice(index, self.items.len())));
            let open = match closes.as_ref().map(|closes| closes()) {
                Some(close) => open.on_key_handler(KeyHandler::from_erased(move |state, event, tx| {
                    let is_close = matches!(event.key, Key::Delete | Key::Backspace) && event.mods == Mods::NONE;
                    if is_close {
                        close.call(state, tx);
                    }
                    is_close
                })),
                None => open,
            };
            let close = closes.map(|closes| {
                let button = row()
                    .key(close_key(self.key.as_str(), index))
                    .role(Role::Button.aria())
                    .label(draw.catalog.close_named(&name))
                    .tab_index(-1)
                    .focus_group_item(false)
                    .size(18.0, 18.0)
                    .mr(5.0)
                    .items_center()
                    .justify_center()
                    .radius(radius::XS)
                    .hover_fill(palette.overlay_hover.color())
                    .child(icon(IconName::X, 11.0, palette.text_muted))
                    .on_press(closes());
                if is_on { button } else { button.group_opacity(0.0, 1.0) }
            });
            let tab = row().h(28.0).items_center().shrink_by(0.0).radius(radius::MD).hover_group();
            let tab = if is_on {
                let ground = tab.fill(palette.panel_background.color());
                outlined(raised(ground, draw.theme.shadows.xs), palette.border)
            } else {
                tab.hover_fill(palette.muted_background.color())
            };
            tab.child(ringed(open, palette)).children(close)
        });
        let list = row()
            .key(self.key.as_str())
            .role(Role::TabList.aria())
            .label(draw.say(&self.label))
            .focus_group()
            .focus_group_axis(FocusGroupAxis::Horizontal)
            .focus_group_wrap(true)
            .items_center()
            .gap(4.0);
        let list = match entry_key(self.key.as_str(), &self.items, self.chosen) {
            Some(entry) => list.focus_group_active(entry),
            None => list,
        };
        let list = list.children(tabs);
        let strip = row().min_w(0.0).shrink().scroll_x().child(list);
        let line = row().w_full().items_center().gap(4.0).child(strip).children(draw.nodes(&self.add));
        around(self.key.as_str(), line)
    }
}
