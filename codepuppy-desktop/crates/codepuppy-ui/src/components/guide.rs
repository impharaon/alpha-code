//! `Guide`: what somebody who is new here does first, step by step, on a card over the window.

use std::sync::{Arc, LazyLock};

use rune::{Align, El, ScrollSpec, col, el, row};

use super::dialog::Over;
use super::draw::{Draw, popup_surface};
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, Node, NodeKey, OptionalLabel, Part, Places, Role, UiIntent, Width};
use crate::columns::MODE_BAR_WIDTH;
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::render::raster_pixels;
use crate::tokens::radius;

/// How far a step is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GuideStepState {
    Done,
    /// The one to do now.
    Now,
    #[default]
    Later,
}

impl GuideStepState {
    /// What the row of the step says at its end.
    const fn words(self) -> Option<Message> {
        match self {
            Self::Done => Some(Message::GuideDone),
            Self::Now => Some(Message::GuideNow),
            Self::Later => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuideStep {
    pub label: ChoiceLabel,
    pub state: GuideStepState,
}

impl GuideStep {
    pub fn new(label: impl Into<ChoiceLabel>, state: GuideStepState) -> GuideStep {
        GuideStep { label: label.into(), state }
    }
}

/// The mark of the product, where this leads, the steps, and under them what is to be done now.
///
/// It opens by itself, so the keyboard is on the card and on none of its buttons: an Enter that was meant for
/// something else presses nothing. For the same reason a press outside leaves it there.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Guide {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    pub description: Option<ChoiceLabel>,
    pub steps: Vec<GuideStep>,
    pub close: Option<UiIntent>,
    pub places: Places<2>,
}

impl Guide {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>, steps: Vec<GuideStep>) -> Guide {
        let key = key.into();
        let places = Places::new(&key);
        Guide { key, title: title.into(), description: None, steps, close: None, places }
    }

    with! {
        /// The line under the title.
        fn description(words: impl Into<OptionalLabel>) => description = words.into().0;
        /// What Escape sends.
        fn close(intent: impl Into<UiIntent>) => close = Some(intent.into());
    }
    places! {
        /// What there is to say of the step that is due, as wide as the card.
        fn children => 0;
        /// The buttons, one under another in the middle: `Button::primary` as wide as the card, `Button::ghost` to leave.
        fn footer => 1;
    }
}

/// The key of the step `index`, from 0, of the guide keyed `guide`.
pub fn guide_step_key(guide: &str, index: usize) -> String {
    format!("{guide}:step{index}")
}

/// The key of what has the keyboard when the guide keyed `guide` opens.
pub fn guide_card_key(guide: &str) -> String {
    format!("{guide}:card")
}

/// The mark of the product, 52 points at each side.
fn mark() -> El {
    static MARK: LazyLock<Arc<[u8]>> =
        LazyLock::new(|| Arc::from(&include_bytes!("../../assets/brand-mark-104.rgba")[..]));
    el().size(52.0, 52.0).shrink_by(0.0).a11y_hidden().pixels(&raster_pixels(104, 104, &MARK))
}

fn drawn_step(draw: &Draw<'_>, guide: &str, index: usize, step: &GuideStep) -> El {
    let palette = draw.palette();
    let is_now = step.state == GuideStepState::Now;
    let (ground, number) =
        if is_now { (palette.text_primary, palette.canvas) } else { (palette.muted_background, palette.text_muted) };
    let inside = match step.state {
        GuideStepState::Done => icon(IconName::Check, 12.0, number),
        GuideStepState::Now | GuideStepState::Later => {
            draw.line((index + 1).to_string(), TextSize::Caption, Weight::Strong, number).shrink_by(0.0)
        }
    };
    let dot = row().size(22.0, 22.0).shrink_by(0.0).items_center().justify_center().radius(11.0).fill(ground.color());
    let label = draw.say(&step.label);
    let (weight, ink) =
        if is_now { (Weight::Medium, palette.text_primary) } else { (Weight::Regular, palette.text_secondary) };
    let status = step.state.words().map(|words| draw.word(words));
    let read = std::iter::once(label.as_str()).chain(status).collect::<Vec<_>>().join(" ");
    let status = status.map(|words| draw.line(words, TextSize::Caption, Weight::Regular, palette.text_muted));
    row()
        .key(guide_step_key(guide, index))
        .role(Role::ListItem.aria())
        .label(read)
        .w_full()
        .min_h(48.0)
        .items_center()
        .gap(12.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], palette.divider.color())
        .child(dot.child(inside))
        .child(draw.label(label, TextSize::Label, weight, ink).grow(1.0))
        .children(status)
}

impl Part for Guide {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Dialog
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        tell(Fact::Words(self.description.as_ref()));
        for step in &self.steps {
            tell(Fact::Words(Some(&step.label)));
        }
        tell(Fact::Sends(self.close));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let described = self.description.as_ref().map(|words| draw.say(words));
        let over = Over {
            key: &self.key,
            role: Role::Dialog,
            name: draw.say(&self.title),
            described: described.clone(),
            close: self.close,
            closes_outside: false,
        };
        let title = draw.heading(&self.title, TextSize::Heading, 3).align(Align::Center).mt(16.0);
        let description = described.map(|words| {
            draw.words(words, TextSize::Small, Weight::Regular, palette.text_muted).align(Align::Center).mt(6.0)
        });
        let steps = self.steps.iter().enumerate().map(|(index, step)| drawn_step(draw, &self.key, index, step));
        let steps = col()
            .role(Role::List.aria())
            .w_full()
            .mt(22.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], palette.divider.color())
            .children(steps);
        let (said, buttons) = (self.places.at(0), self.places.at(1));
        let said = (!said.is_empty()).then(|| col().w_full().gap(8.0).mt(16.0).children(draw.in_column(said)));
        let buttons = (!buttons.is_empty())
            .then(|| col().w_full().items_center().gap(8.0).mt(22.0).children(draw.nodes(buttons)));
        let body = col()
            .key(guide_card_key(&self.key))
            .role(Role::Group.aria())
            .label(draw.say(&self.title))
            .w_full()
            .items_center()
            .pt(32.0)
            .pb(20.0)
            .px(32.0)
            .focusable(true)
            .tab_index(-1)
            .autofocus()
            .no_focus_ring()
            .child(mark())
            .child(title)
            .children(description)
            .child(steps)
            .children(said)
            .children(buttons);
        let panel = popup_surface(col(), draw.theme)
            .radius(radius::X2L)
            .w(440.0)
            .max_w_full()
            .max_h_full()
            .child(rune_headless::dialog_focus_shield())
            .child(col().w_full().min_h(0.0).shrink().scroll(ScrollSpec::default()).child(body));
        // In the middle of what is beside the bar of the modes, as in the released client.
        over.mount(draw, panel, col().center().padding(24.0).pl(MODE_BAR_WIDTH + 24.0))
    }
}
