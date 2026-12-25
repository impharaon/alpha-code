//! What the user writes about a line of the changes, in a box under it, as the released client pins it there
//! (`session-rail/review`): a comment with the buttons that change it, or the field one is written in.

use rune::{El, col, row};

use super::draw::{Draw, outlined};
use super::{Node, NodeKey, Part, Role, TextArea, TextSize, Weight};
use crate::tokens::radius;

/// A comment under its line.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LineComment {
    pub key: NodeKey,
    /// What was written; `None` while it is.
    pub note: Option<String>,
    children: Vec<Node>,
}

impl LineComment {
    /// `note`, and the `buttons` that change it and take it away.
    pub fn written(key: impl Into<NodeKey>, note: impl Into<String>, buttons: Vec<Node>) -> LineComment {
        LineComment { key: key.into(), note: Some(note.into()), children: buttons }
    }

    /// One that is written in `field`, over the `buttons` that end it.
    pub fn editor(key: impl Into<NodeKey>, field: TextArea, buttons: Vec<Node>) -> LineComment {
        let children = std::iter::once(Node::from(field)).chain(buttons).collect();
        LineComment { key: key.into(), note: None, children }
    }
}

impl Part for LineComment {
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

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let made = match &self.note {
            Some(note) => {
                let words = draw.words(note.clone(), TextSize::Small, Weight::Regular, palette.text_primary);
                let buttons = row().shrink_by(0.0).gap(2.0).children(draw.nodes(&self.children));
                row()
                    .items_start()
                    .gap(8.0)
                    .padding(9.0)
                    .pl(13.0)
                    .child(words.selectable(true).grow(1.0))
                    .child(buttons)
            }
            None => {
                let (field, buttons) = self.children.split_at(1);
                let buttons = row().w_full().justify_end().items_center().gap(8.0).children(draw.nodes(buttons));
                col().gap(8.0).padding(9.0).children(draw.nodes(field)).child(buttons)
            }
        };
        let box_ = made.key(&*self.key).role(Role::Group.aria()).w_full().radius(radius::SM);
        outlined(box_.fill(palette.canvas.color()), palette.border)
    }
}
