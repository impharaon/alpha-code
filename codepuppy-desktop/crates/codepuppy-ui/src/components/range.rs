//! `Slider` and `NumberStepper`: a whole number between two bounds.
//!
//! Both tell the new number as [`UiIntent::Choose`](crate::UiIntent::Choose) with their key and, as the
//! index, how far it is above the least one: `least + index` is the number.

use std::ops::RangeInclusive;
use std::rc::Rc;

use rune::{BoolHandler, El, Key, KeyHandler, StateAccess, StepHandler, Tx, TxHandler, ValueHandler, el, row};

use super::draw::{Draw, around, outlined, raised, ringed, soft};
use super::field::Around;
use super::item::ListKey;
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, Gate, Memory, OptionalLabel, Part, Role, Width};
use crate::icons::{IconName, icon};
use crate::tokens::{focus, radius};

/// The numbers a control goes through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bounds {
    least: i32,
    most: i32,
    by: u32,
}

impl Bounds {
    fn new(bounds: RangeInclusive<i32>) -> Bounds {
        let (least, most) = bounds.into_inner();
        Bounds { least, most: most.max(least), by: 1 }
    }

    fn take(self, number: i64) -> i32 {
        let number = number.clamp(i64::from(self.least), i64::from(self.most));
        i32::try_from(number).unwrap_or(self.least)
    }

    fn stepped(self, from: i32, steps: i32) -> i32 {
        self.take(i64::from(from) + i64::from(steps) * i64::from(self.by))
    }

    /// How far `number` is above the least one.
    fn above(self, number: i32) -> usize {
        usize::try_from(i64::from(number) - i64::from(self.least)).unwrap_or_default()
    }
}

/// Gives the page a new number.
type Give = Rc<dyn Fn(StateAccess<'_>, i32, &mut Tx)>;

fn giver(draw: &Draw<'_>, key: &ListKey, bounds: Bounds, shown: i32) -> Give {
    let (send, key, count) = (Rc::clone(&draw.send), key.clone(), bounds.above(bounds.most).saturating_add(1));
    Rc::new(move |state, number, _| {
        if number != shown {
            send(state, key.choice(bounds.above(number), count));
        }
    })
}

/// `number` with its unit.
fn said(number: i32, unit: Option<&str>) -> String {
    match unit {
        Some(unit) if unit.starts_with(|first: char| first.is_ascii_alphabetic()) => format!("{number} {unit}"),
        Some(unit) => format!("{number}{unit}"),
        None => number.to_string(),
    }
}

/// A number that is found by trying: a knob on a line.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Slider {
    pub key: ListKey,
    pub label: ChoiceLabel,
    pub value: i32,
    pub unit: Option<ChoiceLabel>,
    bounds: Bounds,
    pub(crate) gate: Gate,
}

impl Slider {
    pub fn new(
        key: impl Into<ListKey>,
        label: impl Into<ChoiceLabel>,
        value: i32,
        bounds: RangeInclusive<i32>,
    ) -> Slider {
        let bounds = Bounds::new(bounds);
        let value = bounds.take(i64::from(value));
        Slider { key: key.into(), label: label.into(), value, unit: None, bounds, gate: Gate::default() }
    }

    with! {
        /// What is counted, after the number.
        fn unit(words: impl Into<OptionalLabel>) => unit = words.into().0;
    }
    gated!();

    /// How far one step goes: 1 unless given.
    #[must_use]
    pub fn by(mut self, step: u32) -> Slider {
        self.bounds.by = step.max(1);
        self
    }
}

impl Part for Slider {
    fn key(&self) -> &str {
        self.key.as_str()
    }

    fn role(&self) -> Role {
        Role::Slider
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(self.unit.as_ref()));
        self.gate.facts(tell);
        tell(Fact::Sends(Some(self.key.choice(0, 1))));
    }

    fn width(&self) -> Width {
        Width::Rest
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let key = self.key.as_str();
        let is_usable = self.gate.is_usable();
        let number = draw.memory.dragged(key).filter(|_| is_usable).unwrap_or(self.value);
        let unit = self.unit.as_ref().map(|unit| draw.say(unit));
        let shown = said(number, unit.as_deref());
        let (least, most) = (f64::from(self.bounds.least), f64::from(self.bounds.most));
        let share = if most > least { ((f64::from(number) - least) / (most - least)) as f32 } else { 0.0 };

        let line =
            |share: f32, ink| el().grow(share).shrink().h(4.0).radius(2.0).fill(crate::theme::Swatch::color(ink));
        let knob = el().size(16.0, 16.0).radius(radius::FULL).fill(palette.panel_background.color());
        let knob = raised(knob, draw.theme.shadows.sm).outline(1.0, 0.0, palette.border_strong.color()).focus_ring_for(
            key,
            focus::WIDTH,
            focus::GAP,
            palette.focus_ring.color(),
        );
        let track = row()
            .h(18.0)
            .min_w(140.0)
            .items_center()
            .no_focus_ring()
            .child(line(share, palette.primary))
            .child(knob)
            .child(line(1.0 - share, palette.inset_background));
        let mut slider = rune_headless::Slider::new_f64(key, f64::from(number))
            .range_f64(least..=most)
            .step_f64(f64::from(self.bounds.by))
            .keyboard_step_f64(f64::from(self.bounds.by))
            .knob_size(16.0)
            .label(draw.say(&self.label))
            .value_text(shown.clone())
            .disabled(!is_usable)
            .content(track);
        if is_usable {
            let (memory, bounds) = (draw.memory.clone(), self.bounds);
            let (give, dragged) = (giver(draw, &self.key, bounds, self.value), key.to_owned());
            slider = slider.on_change_f64_handler(Rc::new(move |state, number, is_done, tx| {
                let number = bounds.take(number.round() as i64);
                memory.drag(&dragged, (!is_done).then_some(number));
                if is_done {
                    give(state, number, tx);
                }
            }));
        }
        let name = draw.label(draw.say(&self.label), TextSize::Small, Weight::Medium, palette.text_primary);
        let value = draw.label(shown, TextSize::Label, Weight::Regular, palette.text_muted);
        let head = row().items_center().justify_between().gap(8.0).child(name);
        let head = head.child(value.font_features([(*b"tnum", 1)]));
        let slider = draw.gated(self.key.as_str(), &self.gate, slider.build());
        let whole = around(self.key.as_str(), rune::col().gap(6.0).child(head).child(slider));
        if is_usable { whole } else { whole.opacity(0.45) }
    }
}

/// A number between a minus and a plus. It can be typed too: Return or leaving it gives the page what was
/// typed, Escape drops it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NumberStepper {
    pub key: ListKey,
    pub label: ChoiceLabel,
    pub value: i32,
    pub unit: Option<ChoiceLabel>,
    pub error: Option<ChoiceLabel>,
    pub is_label_shown: bool,
    bounds: Bounds,
    pub(crate) gate: Gate,
}

impl NumberStepper {
    /// `label` is only read: a row or a field beside it says it.
    pub fn new(
        key: impl Into<ListKey>,
        label: impl Into<ChoiceLabel>,
        value: i32,
        bounds: RangeInclusive<i32>,
    ) -> NumberStepper {
        let bounds = Bounds::new(bounds);
        NumberStepper {
            key: key.into(),
            label: label.into(),
            value,
            unit: None,
            error: None,
            is_label_shown: false,
            bounds,
            gate: Gate::default(),
        }
    }

    with! {
        /// What is counted, after the number.
        fn unit(words: impl Into<OptionalLabel>) => unit = words.into().0;
        /// What is wrong with it, under it.
        fn error(words: impl Into<OptionalLabel>) => error = words.into().0;
        /// The label stands above it.
        fn label_shown() => is_label_shown = true;
    }
    gated!();

    /// How far a press on the minus or the plus goes: 1 unless given.
    #[must_use]
    pub fn by(mut self, step: u32) -> NumberStepper {
        self.bounds.by = step.max(1);
        self
    }

    /// The minus or the plus.
    fn button(&self, draw: &Draw<'_>, steps: i32, number: i32) -> El {
        let palette = draw.palette();
        let is_more = steps > 0;
        let (part, name) = if is_more { ("more", IconName::Plus) } else { ("less", IconName::Minus) };
        let next = self.bounds.stepped(number, steps);
        let can = self.gate.is_usable() && next != number;
        let ink = if can { palette.text_secondary } else { palette.text_disabled };
        let button = row()
            .key(format!("{}:{part}", self.key.as_str()))
            .role(Role::Button.aria())
            .label(draw.catalog.step_named(&draw.say(&self.label), is_more))
            .focusable(true)
            .w(28.0)
            .items_center()
            .justify_center()
            .hover_group_pointer()
            .focus_ring(focus::WIDTH, -focus::WIDTH, palette.focus_ring.color());
        if !can {
            return button.child(icon(name, 14.0, ink)).disabled(true);
        }
        let mark = icon(name, 14.0, ink).group_color(palette.text_primary.color());
        let (memory, key) = (draw.memory.clone(), self.key.as_str().to_owned());
        let give = giver(draw, &self.key, self.bounds, self.value);
        soft(button.child(mark)).hover_fill(palette.muted_background.color()).press_on_return().on_press(
            TxHandler::from_erased(move |state, tx| {
                memory.type_in(&key, None);
                give(state, next, tx);
            }),
        )
    }

    /// The number between them, where it is typed.
    fn number(&self, draw: &Draw<'_>, typed: Option<String>) -> El {
        let palette = draw.palette();
        let key = self.key.as_str();
        let is_usable = self.gate.is_usable();
        let unit = self.unit.as_ref().map(|unit| draw.say(unit));
        let ink = if is_usable { palette.text_primary } else { palette.text_disabled };
        let shown = typed.clone().unwrap_or_else(|| self.value.to_string());
        let digits = draw.label(shown, TextSize::Label, Weight::Regular, ink).font_features([(*b"tnum", 1)]);
        let caret = (typed.is_some() && draw.theme.has_keyboard)
            .then(|| el().w(1.0).h(15.0).fill(palette.text_primary.color()));
        let after =
            unit.clone().map(|unit| draw.label(unit, TextSize::Label, Weight::Regular, palette.text_muted).ml(2.0));
        let cell = row()
            .key(key)
            .role(Role::SpinButton.aria())
            .label(draw.say(&self.label))
            .a11y_value(said(self.value, unit.as_deref()))
            .focusable(true)
            .items_center()
            .justify_center()
            .min_w(44.0)
            .px(6.0)
            .border_sides([0.0, 1.0, 0.0, 1.0], palette.border_faint.color())
            .children([digits])
            .children(caret)
            .children(after)
            .range_value(f64::from(self.value), f64::from(self.bounds.least), f64::from(self.bounds.most))
            .range_step(f64::from(self.bounds.by));
        if !is_usable {
            return cell.disabled(true);
        }
        let (bounds, value) = (self.bounds, self.value);
        let give = giver(draw, &self.key, bounds, value);
        let typing = Typing { memory: draw.memory.clone(), key: key.to_owned(), bounds, value, give: Rc::clone(&give) };
        let (leaving, stepping) = (typing.clone(), typing.clone());
        let limit = Rc::clone(&give);
        // As a text field it shows the ring however the focus came.
        ringed(cell, palette)
            .focus_ring(focus::WIDTH, -focus::WIDTH, draw.theme.of_keyboard(palette.focus_ring))
            .focus_ring_always()
            .cursor(rune::Cursor::Text)
            .on_key_handler(KeyHandler::from_erased(move |state, event, tx| {
                !(event.mods.cmd || event.mods.ctrl) && typing.press(state, &event.key, tx)
            }))
            .on_focus_change_handler(BoolHandler::from_erased(move |state, is_focused, tx| {
                if !is_focused {
                    leaving.commit(state, tx);
                }
            }))
            .on_step_handler(StepHandler::from_erased(move |state, steps, tx| {
                let from = stepping.number();
                stepping.memory.type_in(&stepping.key, None);
                (stepping.give)(state, bounds.stepped(from, steps), tx);
            }))
            .on_set_value_handler(ValueHandler::from_erased(move |state, number, tx| {
                limit(state, bounds.take(number.round() as i64), tx);
            }))
    }
}

/// What is typed into a number.
#[derive(Clone)]
struct Typing {
    memory: Memory,
    key: String,
    bounds: Bounds,
    /// The number the page has.
    value: i32,
    give: Give,
}

impl Typing {
    /// The number as it is typed so far, or the one the page has.
    fn number(&self) -> i32 {
        let typed = self.memory.typed(&self.key).and_then(|typed| typed.parse::<i64>().ok());
        typed.map_or(self.value, |typed| self.bounds.take(typed))
    }

    fn commit(&self, state: StateAccess<'_>, tx: &mut Tx) {
        let number = self.number();
        self.memory.type_in(&self.key, None);
        (self.give)(state, number, tx);
    }

    /// Takes a key and says whether it was one for it.
    fn press(&self, state: StateAccess<'_>, key: &Key, tx: &mut Tx) -> bool {
        let typed = self.memory.typed(&self.key);
        match key {
            Key::Text(text) => {
                let mut number = typed.unwrap_or_default();
                let is_sign = text == "-" && number.is_empty() && self.bounds.least < 0;
                if !is_sign && (text.is_empty() || !text.chars().all(|digit| digit.is_ascii_digit())) {
                    return false;
                }
                number.push_str(text);
                number.truncate(11);
                self.memory.type_in(&self.key, Some(number));
                true
            }
            Key::Backspace => {
                let mut number = typed.unwrap_or_else(|| self.value.to_string());
                number.pop();
                self.memory.type_in(&self.key, Some(number));
                true
            }
            Key::Enter if typed.is_some() => {
                self.commit(state, tx);
                true
            }
            Key::Escape if typed.is_some() => {
                self.memory.type_in(&self.key, None);
                true
            }
            _ => false,
        }
    }
}

impl Part for NumberStepper {
    fn key(&self) -> &str {
        self.key.as_str()
    }

    fn role(&self) -> Role {
        Role::SpinButton
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(self.unit.as_ref()));
        tell(Fact::Words(self.error.as_ref()));
        self.gate.facts(tell);
        tell(Fact::Sends(Some(self.key.choice(0, 1))));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let typed = draw.memory.typed(self.key.as_str()).filter(|_| self.gate.is_usable());
        let stepper = row()
            .key(format!("{}:frame", self.key.as_str()))
            .role("none")
            .items_stretch()
            .min_h(32.0)
            .radius(radius::SM)
            .clip_rounded(radius::SM)
            .fill(palette.panel_background.color())
            .child(self.button(draw, -1, self.value))
            .child(self.number(draw, typed))
            .child(self.button(draw, 1, self.value));
        let stepper = outlined(raised(stepper, draw.theme.shadows.xs), palette.border);
        let around = Around {
            label: self.is_label_shown.then_some(&self.label),
            is_required: false,
            hint: None,
            error: self.error.as_ref(),
            is_aside: false,
        };
        let key = self.key.as_str();
        around.drawn(draw, key, draw.gated(key, &self.gate, stepper))
    }
}
