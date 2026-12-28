//! `Switch`, `Checkbox` and `RadioGroup`.

use rune::{Curve, El, FocusGroupAxis, col, el, row};

use super::draw::{Draw, outlined, raised, ringed, soft};
use super::item::{Chosen, Item, ListKey, entry_key, item_key};
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, Gate, NodeKey, Part, Role, UiIntent, Width};
use crate::icons::{IconName, icon};
use crate::tokens::{motion, radius};

/// The line of a control and its words `shown`: the whole line is the control, the ring is around the
/// square or the track alone.
fn choice_line(draw: &Draw<'_>, key: &str, role: Role, name: String, control: El, shown: Option<El>) -> El {
    let line = row()
        .key(key)
        .role(role.aria())
        .label(name)
        .focusable(true)
        .no_focus_ring()
        .items_center()
        .max_w_full()
        .child(ringed(control, draw.palette()));
    match shown {
        Some(words) => line.gap(8.0).min_h(28.0).child(words),
        None => line,
    }
}

/// `line` with what a press on it sends, unless `gate` holds it. One that says why it cannot be used is
/// still reached, so that the reason is read.
fn pressable(draw: &Draw<'_>, line: El, gate: &Gate, press: Option<UiIntent>) -> El {
    match press {
        _ if gate.reason.is_some() => line.aria_disabled(true),
        _ if !gate.is_enabled => line.disabled(true),
        Some(intent) => line.press_on_return().on_press(draw.press(intent)),
        None => line,
    }
}

/// Something that is on or off, at once: no button is pressed after it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Switch {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub is_on: bool,
    pub is_bare: bool,
    pub is_busy: bool,
    pub press: Option<UiIntent>,
    pub(crate) gate: Gate,
}

impl Switch {
    /// With its words after it.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, is_on: bool) -> Switch {
        let (key, label) = (key.into(), label.into());
        Switch { key, label, is_on, is_bare: false, is_busy: false, press: None, gate: Gate::default() }
    }

    /// Without words, at the end of a row whose title says `name`; the name is read.
    pub fn bare(key: impl Into<NodeKey>, name: impl Into<ChoiceLabel>, is_on: bool) -> Switch {
        Switch { is_bare: true, ..Switch::new(key, name, is_on) }
    }

    with! {
        /// The change is on its way: it is not pressed again.
        fn busy(is_busy: bool) => is_busy = is_busy;
        /// What a press sends.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
    }
    gated!();
}

/// The track with its thumb at the end when it is on.
pub(crate) fn drawn_switch(draw: &Draw<'_>, is_on: bool, is_busy: bool) -> El {
    let palette = draw.palette();
    let ink = if is_on { palette.on_primary } else { palette.switch_thumb };
    let mut thumb = el().absolute(2.0, 2.0).size(14.0, 14.0).radius(7.0).fill(ink.color());
    if is_busy {
        thumb = thumb.outline(2.0, 0.0, palette.canvas.color());
    }
    let thumb = raised(thumb, draw.theme.shadows.thumb).offset(if is_on { 14.0 } else { 0.0 }, 0.0);
    let track = el().size(32.0, 18.0).radius(9.0).a11y_hidden();
    let track = if is_on {
        track.fill(palette.primary.color())
    } else {
        outlined(track.fill(palette.inset_background.color()), palette.divider)
    };
    track.animated_changes().child(thumb.offset_motion(Curve::tween(motion::BASE, motion::EASE)))
}

impl Part for Switch {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Switch
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        self.gate.facts(tell);
        tell(Fact::Sends(self.press));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let name = draw.say(&self.label);
        let control = drawn_switch(draw, self.is_on, self.is_busy);
        let control = if self.gate.is_usable() { control } else { control.opacity(0.4) };
        let ink = draw.palette().text_primary;
        let words = (!self.is_bare).then(|| draw.label(name.clone(), TextSize::Label, Weight::Regular, ink));
        let line = choice_line(draw, &self.key, Role::Switch, name, control, words).checked(self.is_on);
        let press = self.press.filter(|_| !self.is_busy);
        draw.gated(&self.key, &self.gate, pressable(draw, line.busy(self.is_busy), &self.gate, press))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Checked {
    On,
    #[default]
    Off,
    /// Some of what it stands for.
    Mixed,
}

impl From<bool> for Checked {
    fn from(is_on: bool) -> Checked {
        if is_on { Checked::On } else { Checked::Off }
    }
}

/// One of several things that can each be ticked.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Checkbox {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub checked: Checked,
    pub is_bare: bool,
    pub press: Option<UiIntent>,
    pub(crate) gate: Gate,
}

impl Checkbox {
    /// `checked` is a `bool`, or [`Checked::Mixed`] for some of what it stands for.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, checked: impl Into<Checked>) -> Checkbox {
        let (key, label, checked) = (key.into(), label.into(), checked.into());
        Checkbox { key, label, checked, is_bare: false, press: None, gate: Gate::default() }
    }

    with! {
        /// Without words, beside something that says its name; the name is read.
        fn bare() => is_bare = true;
        /// What a press sends.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
    }
    gated!();
}

/// The square with its tick.
pub(crate) fn drawn_check(draw: &Draw<'_>, checked: Checked) -> El {
    let palette = draw.palette();
    let square = row().size(16.0, 16.0).items_center().justify_center().radius(radius::XS).a11y_hidden();
    let tick = match checked {
        Checked::Off => return outlined(square.fill(palette.panel_background.color()), palette.border_strong),
        Checked::On => IconName::Check,
        Checked::Mixed => IconName::Minus,
    };
    square.fill(palette.primary.color()).child(icon(tick, 12.0, palette.on_primary).icon_stroke_scale(TICK_WEIGHT))
}

/// A tick is drawn 2.6 units wide where a line icon this small has 2.
const TICK_WEIGHT: f32 = 2.6 / 2.0;

impl Part for Checkbox {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Checkbox
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        self.gate.facts(tell);
        tell(Fact::Sends(self.press));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let name = draw.say(&self.label);
        let control = drawn_check(draw, self.checked);
        let control = if self.gate.is_usable() { control } else { control.opacity(0.4) };
        let ink = draw.palette().text_primary;
        let words = (!self.is_bare).then(|| draw.label(name.clone(), TextSize::Label, Weight::Regular, ink));
        let line = choice_line(draw, &self.key, Role::Checkbox, name, control, words);
        let line = match self.checked {
            Checked::On => line.checked(true),
            Checked::Off => line.checked(false),
            Checked::Mixed => line.checked_mixed(),
        };
        draw.gated(&self.key, &self.gate, pressable(draw, line, &self.gate, self.press))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RadioLook {
    /// A round button and words.
    #[default]
    List,
    /// Large choices with an explanation, each in a frame.
    Card,
}

/// One of a few things, all of them in sight. The arrow keys choose.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RadioGroup {
    pub key: ListKey,
    pub label: ChoiceLabel,
    pub items: Vec<Item>,
    pub chosen: Option<usize>,
    pub look: RadioLook,
    pub is_horizontal: bool,
    pub is_enabled: bool,
}

impl RadioGroup {
    /// `label` is read. A choice arrives as [`UiIntent::Choose`] with `key` and the index.
    pub fn new<T: Into<Item>>(
        key: impl Into<ListKey>,
        label: impl Into<ChoiceLabel>,
        items: impl IntoIterator<Item = T>,
    ) -> RadioGroup {
        RadioGroup {
            key: key.into(),
            label: label.into(),
            items: super::item::items(items),
            chosen: None,
            look: RadioLook::default(),
            is_horizontal: false,
            is_enabled: true,
        }
    }

    with! {
        fn chosen(index: impl Into<Chosen>) => chosen = index.into().0;
        /// Large choices with an explanation, each in a frame.
        fn cards() => look = RadioLook::Card;
        /// Side by side.
        fn horizontal() => is_horizontal = true;
        fn enabled(is_enabled: bool) => is_enabled = is_enabled;
    }
}

/// The round button.
pub(crate) fn drawn_radio(draw: &Draw<'_>, is_on: bool) -> El {
    let palette = draw.palette();
    let circle = el().size(16.0, 16.0).radius(8.0).a11y_hidden().fill(palette.panel_background.color());
    if is_on { circle.border(5.0, palette.primary.color()) } else { outlined(circle, palette.border_strong) }
}

impl Part for RadioGroup {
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

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let options = self.items.iter().enumerate().map(|(index, item)| {
            let is_on = self.chosen == Some(index);
            let gate = Gate { is_enabled: item.gate.is_enabled && self.is_enabled, reason: item.gate.reason.clone() };
            let is_usable = gate.is_usable();
            let control = drawn_radio(draw, is_on);
            let control = if is_usable { control } else { control.opacity(0.4) };
            let name = draw.say(&item.label);
            let ink = if is_usable { palette.text_primary } else { palette.text_disabled };
            let mut words = col().shrink().child(draw.label(name.clone(), TextSize::Label, Weight::Regular, ink));
            let detail = item.detail.as_ref().map(|detail| draw.say(detail));
            if let Some(detail) = &detail {
                let ink = if is_usable { palette.text_muted } else { palette.text_disabled };
                words = words.child(draw.label(detail.clone(), TextSize::Caption, Weight::Regular, ink));
            }
            let mut line =
                choice_line(draw, &item_key(self.key.as_str(), index), Role::Radio, name, control, Some(words));
            line = line.checked(is_on).position_in_set(index + 1, self.items.len());
            if let Some(detail) = detail {
                line = line.description(detail);
            }
            if self.look == RadioLook::Card {
                line = line.w_full().gap(10.0).px(12.0).py(10.0).radius(radius::MD);
                line = if is_on {
                    line.border(1.5, palette.primary.color())
                } else {
                    outlined(soft(line), palette.border)
                };
            }
            // One that says why it cannot be chosen is still reached, so that the reason is read.
            line = match &gate.reason {
                Some(reason) => line.aria_disabled(true).help(draw.say(reason)),
                None if !gate.is_enabled => line.disabled(true),
                None => line.press_on_return().on_press(draw.press(self.key.choice(index, self.items.len()))),
            };
            line
        });
        let group = if self.is_horizontal { row().flex_wrap().gap(16.0) } else { col().gap(4.0).items_start() };
        let axis = if self.is_horizontal { FocusGroupAxis::Both } else { FocusGroupAxis::Vertical };
        let group = group
            .key(self.key.as_str())
            .role(Role::RadioGroup.aria())
            .label(draw.say(&self.label))
            .focus_group()
            .focus_group_axis(axis)
            .focus_group_wrap(true)
            .max_w_full();
        let group = if self.look == RadioLook::Card && !self.is_horizontal { group.w_full() } else { group };
        let group = match entry_key(self.key.as_str(), &self.items, self.chosen) {
            Some(entry) => group.focus_group_active(entry),
            None => group,
        };
        group.children(options)
    }
}
