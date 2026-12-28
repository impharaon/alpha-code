//! `Avatar`: the first letter of an account on a round ground.

use rune::{El, el};

use super::draw::Draw;
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, NodeKey, Part, Role, Width};

/// Who an account is, where there is little room: the first letter of its name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Avatar {
    pub key: NodeKey,
    pub letter: ChoiceLabel,
    pub label: ChoiceLabel,
    pub is_large: bool,
}

impl Avatar {
    /// `letter` is what stands on it, `label` whose it is, for a reader.
    pub fn new(key: impl Into<NodeKey>, letter: impl Into<ChoiceLabel>, label: impl Into<ChoiceLabel>) -> Avatar {
        Avatar { key: key.into(), letter: letter.into(), label: label.into(), is_large: false }
    }

    with! {
        /// 32 points instead of 28: at the head of a panel.
        fn large() => is_large = true;
    }
}

impl Part for Avatar {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Img
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let (side, size) = if self.is_large { (32.0, TextSize::Small) } else { (28.0, TextSize::Caption) };
        let ground = [(0.0, palette.avatar_from.color()), (1.0, palette.avatar_to.color())];
        el().key(&*self.key)
            .role(Role::Img.aria())
            .label(draw.say(&self.label))
            .size(side, side)
            .radius(side / 2.0)
            .center()
            .linear_gradient(135.0, ground)
            .child(draw.line(draw.say(&self.letter), size, Weight::Strong, palette.on_solid))
    }
}
