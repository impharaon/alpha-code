//! `Badge` and `RiskTag`: a word or a number beside a name.

use codepuppy_contracts::entities::RiskClassification;
use rune::{El, el, icon, row};

use super::draw::{Draw, outlined};
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, NodeKey, OptionalLabel, Part, Role, Width};
use crate::i18n::Message;
use crate::icons::IconName;
use crate::theme::Tone;
use crate::tokens::radius;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BadgeLook {
    /// The ground and words of a tone; [`Tone::Neutral`] is grey.
    Tone(Tone),
    /// Light words on ink.
    Ink,
    /// A line and no ground.
    Outline,
    /// Where a thing comes from: a small square with a line.
    Source,
}

/// A word or a number beside a name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Badge {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub icon: Option<IconName>,
    pub look: BadgeLook,
    pub is_count: bool,
    pub is_square: bool,
    pub is_control: bool,
}

impl Badge {
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>) -> Badge {
        let look = BadgeLook::Tone(Tone::Neutral);
        Badge {
            key: key.into(),
            label: label.into(),
            icon: None,
            look,
            is_count: false,
            is_square: false,
            is_control: false,
        }
    }

    /// How many there are.
    pub fn count(key: impl Into<NodeKey>, count: usize) -> Badge {
        Badge { is_count: true, ..Badge::new(key, count.to_string()) }
    }

    with! {
        fn look(look: BadgeLook) => look = look;
        fn tone(tone: Tone) => look = BadgeLook::Tone(tone);
        /// A small icon before the words.
        fn icon(name: IconName) => icon = Some(name);
        /// Square corners instead of round ends.
        fn square() => is_square = true;
        /// As high as a small button, for a badge that is what a control shows.
        fn control() => is_control = true;
    }
}

/// A badge that says `words`, with `mark` before them.
pub(crate) fn drawn_badge(
    draw: &Draw<'_>,
    words: &str,
    mark: Option<IconName>,
    look: BadgeLook,
    is_count: bool,
    is_square: bool,
) -> El {
    let palette = draw.palette();
    let (fill, ink) = match look {
        BadgeLook::Tone(Tone::Neutral) => (Some(palette.muted_background), palette.text_secondary),
        BadgeLook::Tone(tone) => (Some(palette.tone(tone).surface), palette.tone(tone).on_surface),
        BadgeLook::Ink => (Some(palette.primary), palette.on_primary),
        BadgeLook::Outline | BadgeLook::Source => (None, palette.text_secondary),
    };
    let is_source = look == BadgeLook::Source;
    let (height, side) = match (is_count, is_source) {
        (true, _) => (18.0, 5.0),
        (_, true) => (18.0, 6.0),
        _ => (20.0, 7.0),
    };
    let weight = if is_source { Weight::Regular } else { Weight::Medium };
    let badge = row()
        .items_center()
        .justify_center()
        .px(side)
        .py(draw.inset(height, TextSize::Caption))
        .radius(if is_square || is_source { radius::XS } else { radius::FULL })
        .max_w_full()
        .gap(4.0)
        .children(mark.map(|name| icon(name.drawing(12.0), 12.0).color(ink.color())))
        .child(draw.label(words, TextSize::Caption, weight, ink));
    let badge = if is_count { badge.min_w(18.0) } else { badge };
    match fill {
        Some(fill) => badge.fill(fill.color()),
        None => outlined(badge, palette.border),
    }
}

impl Part for Badge {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Text
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let words = draw.say(&self.label);
        let badge = drawn_badge(draw, &words, self.icon, self.look, self.is_count, self.is_square);
        let badge = if self.is_control { badge.py(draw.inset(24.0, TextSize::Caption)) } else { badge };
        badge.key(&*self.key).role(Role::Text.aria()).label(words)
    }
}

/// How much an action could harm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Risk {
    Low,
    Mid,
    High,
    /// Nobody said.
    Unknown,
}

impl From<RiskClassification> for Risk {
    fn from(risk: RiskClassification) -> Risk {
        match risk {
            RiskClassification::Low => Risk::Low,
            RiskClassification::Mid => Risk::Mid,
            RiskClassification::High => Risk::High,
        }
    }
}

impl Risk {
    pub const fn message(self) -> Message {
        match self {
            Self::Low => Message::RiskLow,
            Self::Mid => Message::RiskMid,
            Self::High => Message::RiskHigh,
            Self::Unknown => Message::RiskUnknown,
        }
    }

    pub const fn tone(self) -> Tone {
        match self {
            Self::Low => Tone::Success,
            Self::Mid => Tone::Warning,
            Self::High => Tone::Danger,
            Self::Unknown => Tone::Neutral,
        }
    }

    /// How many of the three bars are full.
    const fn bars(self) -> usize {
        match self {
            Self::Unknown => 0,
            Self::Low => 1,
            Self::Mid => 2,
            Self::High => 3,
        }
    }
}

/// How much an action could harm: three bars and a word, never a colour alone.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RiskTag {
    pub key: NodeKey,
    pub risk: Risk,
    pub label: Option<ChoiceLabel>,
}

impl RiskTag {
    pub fn new(key: impl Into<NodeKey>, risk: impl Into<Risk>) -> RiskTag {
        RiskTag { key: key.into(), risk: risk.into(), label: None }
    }

    with! {
        /// Other words than those of the level.
        fn label(words: impl Into<OptionalLabel>) => label = words.into().0;
    }
}

/// The tag of `risk` with other `words` than its own, if there are any.
pub(crate) fn drawn_risk(draw: &Draw<'_>, risk: Risk, words: Option<String>) -> El {
    let palette = draw.palette();
    let (fill, ink) = match risk.tone() {
        Tone::Neutral => (palette.muted_background, palette.text_secondary),
        tone => (palette.tone(tone).surface, palette.tone(tone).on_surface),
    };
    let bars = [4.0, 7.0, 10.0].into_iter().enumerate().map(|(at, height)| {
        let bar = el().size(2.5, height).radius(1.0).fill(ink.color());
        if at < risk.bars() { bar } else { bar.opacity(0.25) }
    });
    let words = words.unwrap_or_else(|| draw.word(risk.message()).to_owned());
    row()
        .role(Role::Text.aria())
        .label(words.clone())
        .items_center()
        .gap(4.0)
        .pl(5.0)
        .pr(6.0)
        .py(draw.inset(20.0, TextSize::Caption))
        .radius(radius::XS)
        .fill(fill.color())
        .max_w_full()
        .child(row().h(10.0).items_end().gap(1.5).a11y_hidden().children(bars))
        .child(draw.label(words, TextSize::Caption, Weight::Medium, ink))
}

impl Part for RiskTag {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Text
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.label.as_ref()));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let words = self.label.as_ref().map(|words| draw.say(words));
        drawn_risk(draw, self.risk, words).key(&*self.key)
    }
}
