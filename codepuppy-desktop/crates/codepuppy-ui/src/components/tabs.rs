//! `Tabs` and `SegmentedControl`.

use rune::{El, FocusGroupAxis, col, el, row};

use super::draw::{Draw, around, outlined, raised, ringed, soft};
use super::item::{Chosen, Item, ListKey, entry_key, item_key};
use super::layout::{TextSize, Weight};
use super::status::{Status, status_dot};
use super::{ChoiceLabel, Fact, Node, Part, Role, Width};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::theme::Tone;
use crate::tokens::radius;

/// The key of the button that closes the tab at `index` of the tabs `key`.
pub fn close_key(key: &str, index: usize) -> String {
    format!("{}:close", item_key(key, index))
}

/// The panels of a page, one at a time. The page puts the panel of the chosen tab under them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Tabs {
    pub key: ListKey,
    pub label: ChoiceLabel,
    pub items: Vec<Item>,
    pub chosen: Option<usize>,
    pub gap: u16,
    pub actions: Vec<Node>,
}

impl Tabs {
    /// `label` is read. A choice arrives as [`UiIntent::Choose`](crate::UiIntent::Choose) with `key` and
    /// the index.
    pub fn new<T: Into<Item>>(
        key: impl Into<ListKey>,
        label: impl Into<ChoiceLabel>,
        items: impl IntoIterator<Item = T>,
        chosen: impl Into<Chosen>,
    ) -> Tabs {
        let items = super::item::items(items);
        Tabs { key: key.into(), label: label.into(), items, chosen: chosen.into().0, gap: 16, actions: Vec::new() }
    }

    with! {
        /// Points between two tabs: 16 unless given.
        fn gap(points: u16) => gap = points;
        /// Buttons at the end of the line.
        fn actions(actions: Vec<Node>) => actions = actions;
    }
}

impl Part for Tabs {
    fn key(&self) -> &str {
        self.key.as_str()
    }

    fn role(&self) -> Role {
        Role::TabList
    }

    fn nodes(&self) -> &[Node] {
        &self.actions
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.actions
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        self.items.iter().for_each(|item| item.facts(tell));
        tell(Fact::Sends(Some(self.key.choice(0, self.items.len()))));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        // Tabs that can be closed are as many as the user opened: they stay on one line and get narrow.
        let is_one_line = self.items.iter().any(|item| item.close.is_some());
        let tabs = self.items.iter().enumerate().map(|(index, item)| {
            let is_on = self.chosen == Some(index);
            let is_usable = item.gate.is_usable();
            let (ink, weight) = match (is_usable, is_on) {
                (false, _) => (palette.text_disabled, Weight::Regular),
                (true, true) => (palette.text_primary, Weight::Medium),
                (true, false) => (palette.text_secondary, Weight::Regular),
            };
            let hovered = |el: El| if is_usable { el.group_color(palette.text_primary.color()) } else { el };
            let name = draw.say(&item.label);
            let words = if is_one_line {
                draw.line(name.clone(), TextSize::Label, weight, ink).help_when_truncated(name.clone())
            } else {
                draw.label(name.clone(), TextSize::Label, weight, ink)
            };
            let count = item.count.map(|count| {
                let look = super::BadgeLook::Tone(Tone::Neutral);
                super::badge::drawn_badge(draw, &count.to_string(), None, look, true, false).a11y_hidden()
            });
            // Under the whole tab, and with the button that closes it under that as well.
            let line = el().pin(Some(0.0), None, Some(0.0), Some(0.0)).h(2.0).radius(1.0);
            let line = is_on.then(|| line.fill(palette.primary.color()));
            let (line, whole_line) = if item.close.is_some() { (None, line) } else { (line, None) };
            let tab = row()
                .key(item.key_in(self.key.as_str(), index))
                .role(Role::Tab.aria())
                .label(name.clone())
                .focusable(true)
                .a11y_selected(is_on)
                .position_in_set(index + 1, self.items.len())
                .items_center()
                .gap(6.0)
                .px(2.0)
                .py(draw.inset(36.0, TextSize::Label))
                .radius(radius::XS)
                .hover_group_pointer()
                .children(item.lead(draw, ink).map(hovered))
                .child(hovered(words))
                .children(item.is_running.then(|| status_dot(draw, &Status::Running)))
                .children(count)
                .children(line);
            let said: Vec<String> = [
                item.is_running.then(|| draw.word(Message::CommonRunning).to_owned()),
                item.count.map(|count| count.to_string()),
            ]
            .into_iter()
            .flatten()
            .collect();
            let tab = if said.is_empty() { tab } else { tab.description(said.join(" ")) };
            let tab = ringed(tab, palette);
            let tab = match &item.gate.reason {
                Some(reason) => tab.aria_disabled(true).help(draw.say(reason)),
                None if !is_usable => tab.disabled(true),
                None => tab.press_on_return().on_press(draw.press(self.key.choice(index, self.items.len()))),
            };
            let Some(close) = item.close else { return if is_one_line { tab } else { tab.shrink() } };
            // The button stands on the tab, but is a control of its own that Tab passes by.
            let hover = palette.overlay_hover.color();
            let button = row()
                .key(close_key(self.key.as_str(), index))
                .role(Role::Button.aria())
                .label(draw.catalog.close_named(&name))
                .tab_index(-1)
                .focus_group_item(false)
                .size(16.0, 16.0)
                .items_center()
                .justify_center()
                .radius(radius::XS)
                .hover_group_pointer()
                .hover_fill(hover)
                .child(icon(IconName::X, 12.0, palette.text_muted).group_color(palette.text_primary.color()))
                .on_press(draw.press(close));
            let tab = row().items_center().gap(4.0).shrink().child(tab.shrink()).child(button).children(whole_line);
            around(&item.key_in(self.key.as_str(), index), tab)
        });
        let list = row()
            .key(self.key.as_str())
            .role(Role::TabList.aria())
            .label(draw.say(&self.label))
            .focus_group()
            .focus_group_axis(FocusGroupAxis::Horizontal)
            .focus_group_wrap(true)
            .gap(f32::from(self.gap))
            .grow(1.0)
            .min_w(0.0)
            .shrink();
        let list = if is_one_line { list } else { list.flex_wrap() };
        let list = match entry_key(self.key.as_str(), &self.items, self.chosen) {
            Some(entry) => list.focus_group_active(entry),
            None => list,
        };
        let line = row().w_full().border_sides([0.0, 0.0, 1.0, 0.0], palette.border_faint.color());
        let actions = (!self.actions.is_empty())
            .then(|| row().items_center().gap(2.0).pl(4.0).children(draw.nodes(&self.actions)));
        around(self.key.as_str(), line.child(list.children(tabs)).children(actions))
    }
}

/// How the same things are shown, or which of them: a few words in one frame.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Segmented {
    pub key: ListKey,
    pub label: ChoiceLabel,
    pub items: Vec<Item>,
    pub chosen: Option<usize>,
    pub is_small: bool,
    pub is_wide: bool,
    pub is_repeating: bool,
    pub(crate) is_quiet: bool,
}

impl Segmented {
    /// `label` is read. A choice arrives as [`UiIntent::Choose`](crate::UiIntent::Choose) with `key` and
    /// the index; a press on the chosen one does nothing.
    pub fn new<T: Into<Item>>(
        key: impl Into<ListKey>,
        label: impl Into<ChoiceLabel>,
        items: impl IntoIterator<Item = T>,
        chosen: impl Into<Chosen>,
    ) -> Segmented {
        let (items, chosen) = (super::item::items(items), chosen.into().0);
        let (key, label) = (key.into(), label.into());
        Segmented { key, label, items, chosen, is_small: false, is_wide: false, is_repeating: false, is_quiet: false }
    }

    /// As the review of changes has it: small, the chosen one neither heavier nor with a line around it.
    pub(crate) fn quiet(mut self) -> Segmented {
        self.is_quiet = true;
        self
    }

    with! {
        /// 26 points high instead of 30.
        fn sm() => is_small = true;
        /// As wide as the column, each segment as wide as the others.
        fn wide() => is_wide = true;
        /// A press on the chosen one arrives too, where it does more than choose.
        fn repeating() => is_repeating = true;
    }
}

impl Part for Segmented {
    fn key(&self) -> &str {
        self.key.as_str()
    }

    fn role(&self) -> Role {
        Role::RadioGroup
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        self.items.iter().for_each(|item| item.facts(tell));
        tell(Fact::Sends(Some(self.key.choice(0, self.items.len()))));
    }

    fn width(&self) -> Width {
        if self.is_wide { Width::Full } else { Width::Own }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let (height, side, corner, size) = match (self.is_quiet, self.is_small) {
            (true, _) => (22.6, 10.0, radius::XS, TextSize::Caption),
            (false, true) => (22.0, 8.0, radius::SM, TextSize::Caption),
            (false, false) => (26.0, 10.0, radius::SM, TextSize::Small),
        };
        let segments = self.items.iter().enumerate().map(|(index, item)| {
            let is_on = self.chosen == Some(index);
            let is_usable = item.gate.is_usable();
            let (ink, weight) = match (is_usable, is_on) {
                (false, _) => (palette.text_disabled, Weight::Regular),
                (true, true) if !self.is_quiet => (palette.text_primary, Weight::Medium),
                (true, true) => (palette.text_primary, Weight::Regular),
                (true, false) => (palette.text_secondary, Weight::Regular),
            };
            let hovered = |el: El| if is_usable { el.group_color(palette.text_primary.color()) } else { el };
            let name = draw.say(&item.label);
            let count = item.count.map(|count| {
                let count = draw.label(count.to_string(), size, Weight::Regular, palette.text_muted);
                count.font_features([(*b"tnum", 1)])
            });
            let segment = row()
                .key(item_key(self.key.as_str(), index))
                .role(Role::Radio.aria())
                .label(name.clone())
                .focusable(true)
                .no_focus_follows()
                .checked(is_on)
                .position_in_set(index + 1, self.items.len())
                .items_center()
                .justify_center()
                .gap(6.0)
                .px(side)
                .py(draw.inset(height, size))
                .radius(corner)
                .max_w_full()
                .hover_group_pointer()
                .children(item.lead(draw, ink).map(hovered))
                .child(hovered(draw.label(name, size, weight, ink)))
                .children(count);
            let segment = match item.count {
                Some(count) => segment.description(count.to_string()),
                None => segment,
            };
            let segment = if self.is_wide { segment.grow(1.0).flex_basis(0.0).shrink() } else { segment };
            let segment = if is_on {
                let ground = raised(segment.fill(palette.panel_background.color()), draw.theme.shadows.xs);
                if self.is_quiet { ground } else { outlined(ground, palette.divider) }
            } else {
                soft(segment)
            };
            let segment = ringed(segment, palette);
            match &item.gate.reason {
                Some(reason) => segment.aria_disabled(true).help(draw.say(reason)),
                None if !is_usable => segment.disabled(true),
                None if is_on && !self.is_repeating => segment,
                None => segment.press_on_return().on_press(draw.press(self.key.choice(index, self.items.len()))),
            }
        });
        let group = row()
            .key(self.key.as_str())
            .role(Role::RadioGroup.aria())
            .label(draw.say(&self.label))
            .focus_group()
            .focus_group_axis(FocusGroupAxis::Both)
            .focus_group_wrap(true)
            .items_center()
            .flex_wrap()
            .gap(2.0)
            .padding(2.0)
            .radius(if self.is_quiet { radius::SM } else { radius::MD })
            .max_w_full()
            .fill(palette.muted_background.color());
        let group = match entry_key(self.key.as_str(), &self.items, self.chosen) {
            Some(entry) => group.focus_group_active(entry),
            None => group,
        };
        let group = group.children(segments);
        if self.is_wide {
            return group.w_full();
        }
        around(self.key.as_str(), col().items_start().max_w_full().child(group))
    }
}
