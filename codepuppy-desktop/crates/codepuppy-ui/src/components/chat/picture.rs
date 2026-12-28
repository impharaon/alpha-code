//! A picture the assistant had made, with what there is to know and to do of it, as the released client shows it in a
//! chat (`cards/cloud-image-card.tsx`, `.a-ig-*` of `cards.css`).

use rune::text::measure_lines;
use rune::{El, SurfaceFit, col, el, row};

use super::super::clock::running_time;
use super::super::draw::{Draw, Picture, around, outlined, pulse};
use super::super::layout::{TextSize, Weight};
use super::super::{ChoiceLabel, Fact, Node, NodeKey, OptionalLabel, Part, Role, UiIntent};
use super::steps::{arrow, fold, step_ring};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::render::raster_pixels;
use crate::theme::Tone;
use crate::tokens::radius;

const WIDTH: f32 = 480.0;
/// The picture stands in a square, whatever its shape.
const PLACE: f32 = 456.0;
/// How wide its description is.
const WORDS: f32 = 452.0;
/// How many lines of a description show before somebody asks for the rest.
const LINES: usize = 2;

/// How it is with the picture, before the words that say so.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PictureSign {
    /// Somebody works on it.
    Live,
    /// It is being fetched.
    Busy,
    Warning,
    Failed,
    Quiet,
}

/// What stands where the picture belongs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PicturePlace {
    /// Nothing yet, or words about it.
    Empty(Option<ChoiceLabel>),
    Shown {
        picture: Picture,
        /// What a press does, for readers.
        name: ChoiceLabel,
        press: UiIntent,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PictureCard {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    pub state: Option<(PictureSign, ChoiceLabel)>,
    /// When it was begun, in milliseconds since the epoch: the head says how long it takes.
    pub since: Option<i64>,
    pub place: Option<PicturePlace>,
    /// What happened, and what helps.
    pub notice: Option<(Tone, ChoiceLabel, Option<ChoiceLabel>)>,
    pub prompt: String,
    /// Its size.
    pub measures: Option<String>,
    pub hint: Option<ChoiceLabel>,
    /// The buttons.
    pub actions: Vec<Node>,
    /// What else is known of it, each under its name.
    pub details: Vec<(ChoiceLabel, ChoiceLabel)>,
}

impl PictureCard {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>, prompt: impl Into<String>) -> PictureCard {
        PictureCard {
            key: key.into(),
            title: title.into(),
            state: None,
            since: None,
            place: None,
            notice: None,
            prompt: prompt.into(),
            measures: None,
            hint: None,
            actions: Vec::new(),
            details: Vec::new(),
        }
    }

    with! {
        fn state(sign: PictureSign, words: impl Into<ChoiceLabel>) => state = Some((sign, words.into()));
        fn since(began: Option<i64>) => since = began;
        fn place(place: PicturePlace) => place = Some(place);
        fn notice(tone: Tone, words: impl Into<ChoiceLabel>, help: impl Into<OptionalLabel>)
            => notice = Some((tone, words.into(), help.into().0));
        fn measures(size: Option<String>) => measures = size;
        fn hint(words: impl Into<ChoiceLabel>) => hint = Some(words.into());
        fn actions(buttons: Vec<Node>) => actions = buttons;
        /// They show after a press on a word of their own.
        fn details(facts: Vec<(ChoiceLabel, ChoiceLabel)>) => details = facts;
    }

    fn head(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let state = self.state.as_ref().map(|(sign, words)| {
            let dot = |ink: crate::theme::Swatch| {
                el().size(7.0, 7.0).shrink_by(0.0).radius(radius::FULL).fill(ink.color()).a11y_hidden()
            };
            let sign = match sign {
                PictureSign::Live => pulse(palette, 7.0),
                PictureSign::Busy => draw.ring(false),
                PictureSign::Warning => dot(palette.warning.foreground),
                PictureSign::Failed => dot(palette.danger.foreground),
                PictureSign::Quiet => dot(palette.text_muted),
            };
            let words = draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_secondary);
            let clock = self.since.map(|since| {
                let key = format!("{}:clock", self.key);
                draw.clock(key, since, running_time, TextSize::Caption, Weight::Regular, palette.text_muted)
            });
            row().items_center().gap(6.0).shrink_by(0.0).child(sign).child(words).children(clock)
        });
        let title = draw.words(draw.say(&self.title), TextSize::Small, Weight::Strong, palette.text_primary);
        let head = row().w_full().min_h(40.0).items_center().gap(8.0).pl(14.0).pr(12.0);
        let head = head.child(icon(IconName::Image, 16.0, palette.text_secondary)).child(title.grow(1.0));
        head.children(state)
    }

    fn pictured(&self, draw: &Draw<'_>) -> Option<El> {
        let palette = draw.palette();
        let place = row().w_full().h(PLACE).items_center().justify_center().radius(radius::LG);
        let place = place.fill(palette.subtle_background.color());
        let drawn = match self.place.as_ref()? {
            PicturePlace::Empty(words) => place.px(24.0).children(
                words
                    .as_ref()
                    .map(|words| draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted)),
            ),
            PicturePlace::Shown { picture, name, press } => {
                let Picture { width, height, rgba } = picture;
                let shown = el().w_full().h_full().a11y_hidden();
                let shown = shown.pixels_fit(&raster_pixels(*width, *height, rgba), SurfaceFit::Fit);
                let place = place.key(format!("{}:picture", self.key)).role(Role::Button.aria());
                let place = step_ring(place.label(draw.say(name)).focusable(true), palette);
                place.child(shown).press_on_return().on_press(draw.press(*press))
            }
        };
        Some(col().w_full().px(12.0).child(drawn))
    }

    /// The description, two lines of it at first.
    fn described(&self, draw: &Draw<'_>) -> Option<El> {
        let palette = draw.palette();
        if self.prompt.is_empty() {
            return None;
        }
        let key = format!("{}:prompt", self.key);
        let is_open = draw.memory.is_unfolded(&key, false);
        let style = draw.style(TextSize::Small, Weight::Regular);
        let lines = measure_lines(&self.prompt, style, Some(WORDS));
        let shown = match lines.get(LINES - 1) {
            Some((last, _)) if lines.len() > LINES && !is_open => {
                let mut shown = self.prompt.get(..last.end).unwrap_or_default().trim_end().to_owned();
                shown.pop();
                shown.push('…');
                shown
            }
            _ => self.prompt.clone(),
        };
        let words = draw.words(shown, TextSize::Small, Weight::Regular, palette.text_secondary).selectable(true);
        let more = (lines.len() > LINES).then(|| {
            let says = if is_open { Message::PicturePromptLess } else { Message::PicturePromptMore };
            let word = draw.word(says);
            let more = row().key(key.clone()).role(Role::Button.aria()).label(word).focusable(true).expanded(is_open);
            let more = step_ring(more.radius(radius::XS), palette);
            let more = more.child(draw.line(word, TextSize::Caption, Weight::Medium, palette.accent));
            more.press_on_return().on_press(fold(draw, &key, !is_open))
        });
        Some(col().w_full().items_start().gap(2.0).mt(10.0).px(14.0).child(words).children(more))
    }

    fn noticed(&self, draw: &Draw<'_>) -> Option<El> {
        let palette = draw.palette();
        let (tone, words, help) = self.notice.as_ref()?;
        let (ground, edge) = match tone {
            Tone::Warning => (palette.warning.surface, palette.warning.foreground),
            Tone::Danger => (palette.danger.surface, palette.danger.foreground),
            _ => (palette.subtle_background, palette.border),
        };
        let words = draw.words(draw.say(words), TextSize::Small, Weight::Strong, palette.text_primary);
        let help = help
            .as_ref()
            .map(|help| draw.words(draw.say(help), TextSize::Caption, Weight::Regular, palette.text_secondary).mt(2.0));
        let notice = col().w_full().px(12.0).py(10.0).radius(radius::MD).fill(ground.color());
        let notice = notice.border_sides([0.0, 0.0, 0.0, 3.0], edge.color()).child(words).children(help);
        Some(col().w_full().px(12.0).pt(2.0).child(notice.role(Role::Status.aria())))
    }

    fn known(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let facts = self.details.iter().map(|(name, fact)| {
            let name = draw.words(draw.say(name), TextSize::Caption, Weight::Regular, palette.text_muted);
            let fact = draw.words(draw.say(fact), TextSize::Caption, Weight::Regular, palette.text_primary);
            row().w_full().gap(12.0).py(5.0).child(name.w(64.0).shrink_by(0.0)).child(fact.selectable(true))
        });
        let facts = col().w_full().px(12.0).py(4.0).radius(radius::MD).children(facts.collect::<Vec<_>>());
        col().w_full().px(12.0).pb(12.0).child(facts.fill(palette.subtle_background.color()))
    }
}

impl Part for PictureCard {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Region
    }

    fn nodes(&self) -> &[Node] {
        &self.actions
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.actions
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        tell(Fact::Words(self.state.as_ref().map(|(_, words)| words)));
        if let Some((_, words, help)) = &self.notice {
            tell(Fact::Words(Some(words)));
            tell(Fact::Words(help.as_ref()));
        }
        match &self.place {
            Some(PicturePlace::Empty(words)) => tell(Fact::Words(words.as_ref())),
            Some(PicturePlace::Shown { name, press, .. }) => {
                tell(Fact::Words(Some(name)));
                tell(Fact::Sends(Some(*press)));
            }
            None => {}
        }
        tell(Fact::Words(self.hint.as_ref()));
        for (name, fact) in &self.details {
            tell(Fact::Words(Some(name)));
            tell(Fact::Words(Some(fact)));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let key = format!("{}:details", self.key);
        let is_open = !self.details.is_empty() && draw.memory.is_unfolded(&key, false);
        let measures = self.measures.as_ref().map(|size| {
            let size = draw.words(size.clone(), TextSize::Caption, Weight::Regular, palette.text_muted);
            row().w_full().mt(6.0).px(14.0).child(size)
        });
        let hint = self
            .hint
            .as_ref()
            .map(|words| draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted).w_full());
        let more = (!self.details.is_empty()).then(|| {
            let says = if is_open { Message::PictureHideDetails } else { Message::PictureDetails };
            let word = draw.word(says);
            let more = row().key(key.clone()).role(Role::Button.aria()).label(word).focusable(true).expanded(is_open);
            let more = more.items_center().gap(4.0).px(6.0).py(draw.inset(28.0, TextSize::Caption));
            let more = step_ring(more.radius(radius::MD).hover_fill(palette.overlay_hover.color()), palette);
            let more = more.child(draw.line(word, TextSize::Caption, Weight::Medium, palette.text_muted));
            more.child(arrow(is_open, 12.0, palette.text_muted)).press_on_return().on_press(fold(draw, &key, !is_open))
        });
        let has_foot = hint.is_some() || !self.actions.is_empty() || more.is_some();
        let foot = has_foot.then(|| {
            let foot = row().w_full().flex_wrap().items_center().gap(6.0).padding(12.0);
            foot.children(hint).children(draw.nodes(&self.actions)).child(el().grow(1.0)).children(more)
        });
        let card = col().key(&*self.key).role(Role::Region.aria()).label(draw.say(&self.title));
        let card = card.w(WIDTH).max_w_full().radius(radius::XL).fill(palette.panel_background.color());
        let card = outlined(card, palette.border)
            .child(self.head(draw))
            .children(self.pictured(draw))
            .children(self.noticed(draw))
            .children(self.described(draw))
            .children(measures)
            .children(foot)
            .children(is_open.then(|| self.known(draw)));
        around(&self.key, row().w_full().child(card))
    }
}
