//! What a page says in place: `InlineNotice`, `Banner`, `EmptyState` and [`async_boundary`], and the chips
//! that filter a list.

use rune::{Align, El, TxHandler, col, row};

use super::draw::{Draw, outlined, ringed, soft, wrapping_row};
use super::layout::{TextSize, Weight};
use super::{
    Button, ChoiceLabel, Fact, Gate, Node, NodeKey, OptionalLabel, Part, Places, Role, Skeleton, Stack, UiIntent, Width,
};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::theme::Tone;
use crate::tokens::radius;

/// The icon that goes with a tone.
pub(super) const fn tone_icon(tone: Tone) -> IconName {
    match tone {
        Tone::Neutral | Tone::Info => IconName::Info,
        Tone::Success => IconName::CircleCheck,
        Tone::Warning => IconName::Alert,
        Tone::Danger => IconName::CircleAlert,
    }
}

/// A failure is read at once, anything else when the reader comes to it.
const fn tone_role(tone: Tone) -> Role {
    if matches!(tone, Tone::Danger) { Role::Alert } else { Role::Status }
}

/// Something to know, said in the place it is about.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct InlineNotice {
    pub key: NodeKey,
    pub tone: Tone,
    pub title: Option<ChoiceLabel>,
    pub words: ChoiceLabel,
    pub places: Places<2>,
}

impl InlineNotice {
    pub fn new(key: impl Into<NodeKey>, tone: Tone, words: impl Into<ChoiceLabel>) -> InlineNotice {
        let key = key.into();
        let places = Places::new(&key);
        InlineNotice { key, tone, title: None, words: words.into(), places }
    }

    with! {
        /// A line of its own over the words.
        fn title(words: impl Into<OptionalLabel>) => title = words.into().0;
    }
    places! {
        /// More under the words: a list of what is meant.
        fn children => 0;
        /// The buttons at its end.
        fn actions => 1;
    }
}

impl Part for InlineNotice {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        tone_role(self.tone)
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.title.as_ref()));
        tell(Fact::Words(Some(&self.words)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let (fill, mark) = match self.tone {
            Tone::Neutral => (palette.muted_background, palette.text_primary),
            tone => (palette.tone(tone).surface, palette.tone(tone).foreground),
        };
        // The first line is its name, so that what is announced has words; the rest is read as its content.
        let said = draw.say(&self.words);
        let title = self.title.as_ref().map(|title| draw.say(title));
        let name = title.clone().unwrap_or_else(|| said.clone());
        let words = draw.words(said, TextSize::Label, Weight::Regular, palette.text_primary);
        let words = if title.is_none() { words.a11y_hidden() } else { words };
        let title = title.map(|title| {
            let title = draw.words(title, TextSize::Label, Weight::Strong, palette.text_primary);
            title.mb(2.0).a11y_hidden()
        });
        let body = draw.beside_buttons(col()).children(title).child(words);
        let body = body.children(draw.in_column(self.places.at(0)));
        let actions = self.places.at(1);
        let actions = (!actions.is_empty()).then(|| {
            row().self_center().items_center().gap(6.0).flex_wrap().max_w_full().children(draw.nodes(actions))
        });
        row()
            .key(&*self.key)
            .role(self.role().aria())
            .label(name)
            .items_start()
            .gap(10.0)
            .px(12.0)
            .py(10.0)
            .radius(radius::MD)
            .fill(fill.color())
            .child(icon(tone_icon(self.tone), 16.0, mark).mt(2.0))
            .child(wrapping_row().items_start().grow(1.0).shrink().gap(10.0).child(body).children(actions))
    }
}

/// The state of the whole window or of a whole page, in one line at its top, and why it is so in another.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Banner {
    pub key: NodeKey,
    pub tone: Tone,
    pub icon: Option<IconName>,
    pub words: ChoiceLabel,
    pub detail: Option<ChoiceLabel>,
    pub actions: Vec<Node>,
}

impl Banner {
    /// `tone` is one of info, warning and danger.
    pub fn new(key: impl Into<NodeKey>, tone: Tone, words: impl Into<ChoiceLabel>) -> Banner {
        Banner { key: key.into(), tone, icon: None, words: words.into(), detail: None, actions: Vec::new() }
    }

    with! {
        /// Another icon than that of the tone.
        fn icon(name: IconName) => icon = Some(name);
        /// Why it is so, in a line under it.
        fn detail(words: impl Into<OptionalLabel>) => detail = words.into().0;
        /// The buttons at its end.
        fn actions(actions: Vec<Node>) => actions = actions;
    }
}

impl Part for Banner {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        tone_role(self.tone)
    }

    fn nodes(&self) -> &[Node] {
        &self.actions
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.actions
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.words)));
        tell(Fact::Words(self.detail.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let colors = palette.tone(self.tone);
        let ink = if self.tone == Tone::Info { palette.text_primary } else { colors.on_surface };
        let said = draw.say(&self.words);
        let weight = if self.detail.is_some() { Weight::Strong } else { Weight::Regular };
        let words = draw.words(said.clone(), TextSize::Small, weight, ink).a11y_hidden();
        // It is called by its first line, and the other is read as what it has to say.
        let detail =
            self.detail.as_ref().map(|detail| draw.words(draw.say(detail), TextSize::Small, Weight::Regular, ink));
        let actions = (!self.actions.is_empty())
            .then(|| row().items_center().gap(4.0).flex_wrap().max_w_full().children(draw.nodes(&self.actions)));
        row()
            .key(&*self.key)
            .role(self.role().aria())
            .label(said)
            .items_center()
            .gap(10.0)
            .min_h(36.0)
            .pl(16.0)
            .pr(12.0)
            .py(4.0)
            .fill(colors.surface.color())
            .child(icon(self.icon.unwrap_or(tone_icon(self.tone)), 14.0, ink))
            .child(
                wrapping_row()
                    .grow(1.0)
                    .shrink()
                    .gap(10.0)
                    .child(draw.beside_buttons(col()).child(words).children(detail))
                    .children(actions),
            )
    }
}

/// Nothing is here yet: what will be, and how to get there. Not for something that loads or failed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EmptyState {
    pub key: NodeKey,
    pub icon: IconName,
    pub title: ChoiceLabel,
    pub description: Option<ChoiceLabel>,
    pub actions: Vec<Node>,
}

impl EmptyState {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>) -> EmptyState {
        EmptyState {
            key: key.into(),
            icon: IconName::Archive,
            title: title.into(),
            description: None,
            actions: Vec::new(),
        }
    }

    with! {
        fn icon(name: IconName) => icon = name;
        fn description(words: impl Into<OptionalLabel>) => description = words.into().0;
        fn actions(actions: Vec<Node>) => actions = actions;
    }
}

impl Part for EmptyState {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.actions
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.actions
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        tell(Fact::Words(self.description.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let art = row()
            .size(44.0, 44.0)
            .items_center()
            .justify_center()
            .radius(radius::LG)
            .fill(palette.muted_background.color())
            .mb(4.0)
            .a11y_hidden()
            .child(icon(self.icon, 20.0, palette.text_muted));
        let description = self.description.as_ref().map(|words| {
            let words = draw.words(draw.say(words), TextSize::Small, Weight::Regular, palette.text_muted);
            words.align(Align::Center).max_w(360.0).max_w_full()
        });
        let actions = (!self.actions.is_empty()).then(|| {
            let actions = row().mt(8.0).items_center().justify_center().gap(8.0).flex_wrap().max_w_full();
            actions.children(draw.nodes(&self.actions))
        });
        col()
            .key(&*self.key)
            .role(Role::Group.aria())
            .label(draw.say(&self.title))
            .items_center()
            .gap(8.0)
            .px(24.0)
            .py(40.0)
            .child(art)
            .child(draw.heading(&self.title, TextSize::Body, 4).align(Align::Center))
            .children(description)
            .children(actions)
    }
}

/// What a page has of something it has to wait for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// It is on its way. For a moment nothing is shown, then the outline of some lines.
    Loading,
    /// Why it did not come, and what asks for it again.
    Failed(ChoiceLabel, Option<UiIntent>),
    /// It came, and there is nothing in it.
    Empty(EmptyState),
    Ready,
}

/// The place `key` of a page in each [`Phase`]: `ready` gives its nodes once they are there.
pub fn async_boundary(key: &str, phase: Phase, ready: impl FnOnce() -> Vec<Node>) -> Node {
    match phase {
        Phase::Loading => {
            let lines = Skeleton::new(format!("{key}:loading")).lines(3);
            Stack::column(key.to_owned()).padding([4, 0, 4, 0]).child(lines).into()
        }
        Phase::Failed(reason, retry) => {
            let again = retry.map(|retry| {
                let button = Button::new(format!("{key}:retry"), Message::CommonRetry);
                Node::from(button.sm().icon(IconName::Refresh).press(retry))
            });
            let notice = InlineNotice::new(format!("{key}:failed"), Tone::Danger, reason);
            notice.actions(again.into_iter().collect()).into()
        }
        Phase::Empty(empty) => empty.into(),
        Phase::Ready => Stack::column(key.to_owned()).children(ready()).into(),
    }
}

/// A condition of a list that is switched on and off, or the way to add one.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FilterChip {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub value: Option<ChoiceLabel>,
    pub icon: Option<IconName>,
    pub is_on: bool,
    pub is_dashed: bool,
    pub press: Option<UiIntent>,
    pub(crate) gate: Gate,
}

impl FilterChip {
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, is_on: bool) -> FilterChip {
        FilterChip {
            key: key.into(),
            label: label.into(),
            value: None,
            icon: None,
            is_on,
            is_dashed: false,
            press: None,
            gate: Gate::default(),
        }
    }

    with! {
        /// What the condition is set to, after its name.
        fn value(words: impl Into<OptionalLabel>) => value = words.into().0;
        fn icon(name: IconName) => icon = Some(name);
        /// It adds a condition: a dashed line, and it is not on or off.
        fn dashed() => is_dashed = true;
        /// What a press sends.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
    }
    gated!();

    pub(crate) fn drawn(&self, draw: &Draw<'_>, press: Option<TxHandler>) -> El {
        let palette = draw.palette();
        let is_on = self.is_on && !self.is_dashed;
        let ink = if is_on { palette.on_primary } else { palette.text_secondary };
        let hovered = |el: El| if is_on { el } else { el.group_color(palette.text_primary.color()) };
        let label = draw.say(&self.label);
        let value = self.value.as_ref().map(|value| draw.say(value));
        let name = value.as_ref().map_or_else(|| label.clone(), |value| format!("{label} {value}"));
        let value_ink = if is_on { palette.on_primary } else { palette.text_primary };
        let chip = row()
            .key(&*self.key)
            .role(Role::Button.aria())
            .label(name)
            .focusable(true)
            .items_center()
            .gap(6.0)
            .px(10.0)
            .py(draw.inset(28.0, TextSize::Small))
            .radius(radius::FULL)
            .max_w_full()
            .hover_group_pointer()
            .children(self.icon.map(|name| hovered(icon(name, 12.0, ink))))
            .child(hovered(draw.label(label, TextSize::Small, Weight::Regular, ink)))
            .children(value.map(|value| draw.label(value, TextSize::Small, Weight::Medium, value_ink)));
        let chip = match (self.is_dashed, is_on) {
            (true, _) => outlined(chip, palette.border_strong).border_dash(3.0, 3.0),
            (false, true) => chip.checked(true).fill(palette.primary.color()),
            (false, false) => outlined(chip.checked(false), palette.border),
        };
        let chip = ringed(chip, palette);
        match press {
            _ if !self.gate.is_usable() => chip.opacity(0.45).aria_disabled(true),
            Some(press) if is_on => chip.press_on_return().on_press(press),
            Some(press) => soft(chip).hover_fill(palette.overlay_hover.color()).press_on_return().on_press(press),
            None => chip,
        }
    }
}

impl Part for FilterChip {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(self.value.as_ref()));
        self.gate.facts(tell);
        tell(Fact::Sends(self.press));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        draw.gated(&self.key, &self.gate, self.drawn(draw, self.press.map(|intent| draw.press(intent))))
    }
}

/// The conditions of a list, side by side: chips, a search field, a select.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FilterBar {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub children: Vec<Node>,
}

impl FilterBar {
    /// `label` is its name, for a reader.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, children: Vec<Node>) -> FilterBar {
        FilterBar { key: key.into(), label: label.into(), children }
    }
}

impl Part for FilterBar {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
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
        let bar = wrapping_row().key(&*self.key).role(Role::Group.aria()).label(draw.say(&self.label));
        bar.gap(8.0).children(draw.in_row(&self.children))
    }
}
