//! What the user writes about a line of the changes, in a box under it, as the released client pins it there
//! (`session-rail/review`): a comment with the buttons that change it, or the field one is written in. In the message
//! it went with it stands in a box of its own.

use codepuppy_contracts::session::SentComment;
use rune::{El, col, row};

use super::draw::{Draw, outlined};
use super::{Node, NodeKey, Part, Role, TextArea, TextSize, Weight, Width};
use crate::Message;
use crate::icons::{IconName, icon};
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
                let made = col().gap(8.0).padding(9.0).children(draw.nodes(field)).child(buttons);
                // The page may draw it in another place while the user writes: the keyboard goes along with the field.
                field.iter().fold(made, |made, field| made.focus_return(field.key()))
            }
        };
        let box_ = made.key(&*self.key).role(Role::Group.aria()).w_full().radius(radius::SM);
        outlined(box_.fill(palette.canvas.color()), palette.border)
    }
}

/// A comment that went with a message: which line it is about, what stood there, and all that was written.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CommentCard {
    pub key: NodeKey,
    pub comment: SentComment,
}

impl CommentCard {
    pub fn new(key: impl Into<NodeKey>, comment: SentComment) -> CommentCard {
        CommentCard { key: key.into(), comment }
    }

    /// The file with its whole path, and the line.
    fn place(&self) -> String {
        format!("{}:{}", self.comment.path, self.comment.line)
    }

    /// The comment by itself, for whoever takes it along.
    pub(crate) fn told(&self) -> String {
        format!("{}\n{}", self.place(), self.comment.note)
    }
}

impl Part for CommentCard {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::ListItem
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let place = self.place();
        let name = place.rsplit('/').next().unwrap_or(&place).to_owned();
        let old = self.comment.is_outdated.then(|| draw.word(Message::ConversationCommentOutdated));
        let mark = old.map(|old| draw.line(old, TextSize::Caption, Weight::Regular, palette.text_muted).shrink_by(0.0));
        let name = draw.line(name, TextSize::Small, Weight::Medium, palette.text_primary);
        let head = row().max_w_full().items_center().gap(6.0);
        let head = head.child(icon(IconName::Message, 14.0, palette.text_secondary)).child(name).children(mark);
        let code = draw.theme.typography.as_code(draw.style(TextSize::Caption, Weight::Regular));
        let line = Some(self.comment.text.trim()).filter(|line| !line.is_empty());
        let line = line.map(|line| {
            rune::text(line.to_owned()).font(code).color(palette.text_muted.color()).max_w_full().shrink().truncate()
        });
        let note = draw.words(self.comment.note.clone(), TextSize::Small, Weight::Regular, palette.text_primary);
        let note = note.selectable(true).key(format!("{}:note", self.key));
        let card = col().key(&*self.key).role(Role::ListItem.aria()).label(place.clone()).help(place);
        let card = card.max_w_full().gap(5.0).px(12.0).py(9.0).radius(10.0).fill(palette.panel_background.color());
        let card = card.border(1.0, palette.border_faint.color()).child(head).children(line).child(note);
        match old {
            Some(old) => card.description(old),
            None => card,
        }
    }
}
