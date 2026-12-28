//! What became of an extension the assistant looked for or installed (`cards/hub-install-card.tsx` of the released
//! client in the look of its tool cards, `.ui-tool`).

use rune::{El, col, el, row};

use super::super::draw::{Draw, outlined, wrapping_row};
use super::super::layout::{TextSize, Weight};
use super::super::{ChoiceLabel, Fact, Node, NodeKey, OptionalLabel, Part, Places, Role};
use crate::icons::{IconName, icon};
use crate::tokens::{leading, radius};

/// An extension the assistant looks for or installed, under its answer: what was done with which, and below that how
/// it is and what can be done with it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExtensionCard {
    pub key: NodeKey,
    pub icon: IconName,
    pub does: ChoiceLabel,
    pub name: String,
    pub title: Option<ChoiceLabel>,
    pub about: Option<ChoiceLabel>,
    pub lines: Vec<ChoiceLabel>,
    pub places: Places<4>,
}

impl ExtensionCard {
    /// `does` is what is done with the extension called `name`, with `icon` before it.
    pub fn new(
        key: impl Into<NodeKey>,
        icon: IconName,
        does: impl Into<ChoiceLabel>,
        name: impl Into<String>,
    ) -> ExtensionCard {
        let key = key.into();
        let places = Places::new(&key);
        let (does, name) = (does.into(), name.into());
        ExtensionCard { key, icon, does, name, title: None, about: None, lines: Vec::new(), places }
    }

    with! {
        /// What is said of it, in the place of its name.
        fn title(words: impl Into<OptionalLabel>) => title = words.into().0;
        /// What it is, after its name.
        fn about(words: impl Into<OptionalLabel>) => about = words.into().0;
        /// What else there is to say, a line each.
        fn lines(lines: Vec<ChoiceLabel>) => lines = lines;
    }
    places! {
        /// Where it comes from and how it is, at the end of the head.
        fn meta => 0;
        /// Its picture, mostly a framed [`Glyph`](crate::components::Glyph).
        fn lead => 1;
        /// How it is, before the buttons.
        fn state => 2;
        /// The buttons at its end.
        fn actions => 3;
    }

    fn title_words(&self) -> ChoiceLabel {
        self.title.clone().unwrap_or_else(|| self.name.clone().into())
    }
}

impl Part for ExtensionCard {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Status
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.does)));
        for words in self.title.iter().chain(&self.about).chain(&self.lines) {
            tell(Fact::Words(Some(words)));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let (does, title) = (draw.say(&self.does), draw.say(&self.title_words()));
        let about = self.about.as_ref().map(|about| draw.say(about));
        let lines: Vec<String> = self.lines.iter().map(|line| draw.say(line)).collect();
        let read = [Some(does.clone()), Some(title.clone()), about.clone()].into_iter().flatten();
        let read = read.chain(lines.iter().cloned()).collect::<Vec<_>>().join("\n");

        let scale = &draw.theme.typography;
        let mono = scale.code(TextSize::Small.points(scale) * (11.5 / 12.5));
        let name = rune::text(self.name.clone()).font(mono.lh(mono.size * leading::SNUG)).shrink().truncate();
        let small = |words: String, weight, ink| draw.label(words, TextSize::Small, weight, ink);
        // At a size there is no room for on one line, what is done goes on in the next.
        let does = small(does, Weight::Medium, palette.text_primary);
        let does = if scale.body > 20.0 { does } else { does.shrink_by(0.0) };
        let what = draw
            .beside_buttons(row())
            .items_center()
            .gap(8.0)
            .child(icon(self.icon, 14.0, palette.text_muted))
            .child(does)
            .child(name.color(palette.text_muted.color()).a11y_hidden().help_when_truncated(self.name.clone()));
        // It goes under that as one: a dot stays beside the words before it, which wrap where they have to.
        let meta = self.places.at(0);
        let meta = (!meta.is_empty()).then(|| {
            row().items_center().gap(8.0).max_w_full().children(draw.nodes(meta).into_iter().map(|part| part.shrink()))
        });
        let head = wrapping_row().gaps(4.0, 8.0).pl(10.0).pr(6.0).py(draw.inset(36.0, TextSize::Small));
        let head = head.child(what).children(meta);

        let about = about.map(|about| small(about, Weight::Regular, palette.text_muted));
        let title = small(title, Weight::Strong, palette.text_primary);
        let title = row().flex_wrap().items_center().gaps(1.0, 4.0).child(title).children(about);
        let lines = lines.into_iter().map(|line| small(line, Weight::Regular, palette.text_muted));
        let words = draw.beside_buttons(col()).gap(1.0).child(title).children(lines);
        let actions = self.places.at(3);
        let actions = (!actions.is_empty())
            .then(|| row().flex_wrap().items_center().gap(4.0).max_w_full().children(draw.nodes(actions)));
        let body = wrapping_row().gap(10.0).padding(10.0).children(draw.nodes(self.places.at(1))).child(words);
        let body = body.children(draw.nodes(self.places.at(2))).children(actions);

        let line = el().h(1.0).w_full().fill(palette.border_faint.color()).a11y_hidden();
        let card = col().key(&*self.key).role(Role::Status.aria()).label(read).w_full().radius(radius::MD);
        outlined(card.fill(palette.panel_background.color()), palette.border).child(head).child(line).child(body)
    }
}
