//! What the user wrote on lines of the changes, over the message it goes along with.

use codepuppy_contracts::session::CommentId;
use codepuppy_ui::components::{Badge, Button, IconButton, Stack};
use codepuppy_ui::{IconName, Message, Node, UiIntent, nodes};

use crate::FeatureAction;

/// Key of the comments, and what a press there arrives with: a comment to go to and one to take away for each.
pub const COMMENTS: &str = "conversation/comments";

/// A comment as it is called over the message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommentChipView {
    pub id: CommentId,
    pub name: String,
    /// It is about a turn or a file as they are not any more.
    pub is_outdated: bool,
}

/// The comments; nothing without any.
pub(crate) fn node(comments: &[CommentChipView]) -> Option<Node> {
    let chips = comments.iter().enumerate().flat_map(|(at, CommentChipView { name, is_outdated, .. })| {
        let key = |part: &str| format!("{COMMENTS}-{at}:{part}");
        let open = Button::new(key("open"), name.clone()).xs().icon(IconName::Message).press((COMMENTS, 2 * at));
        let old = is_outdated.then(|| Badge::new(key("outdated"), Message::ConversationCommentOutdated).into());
        let remove = IconButton::new(key("remove"), IconName::X, Message::WorkspaceTurnCommentRemove).sm();
        nodes![open].into_iter().chain(old).chain(nodes![remove.press((COMMENTS, 2 * at + 1))])
    });
    (!comments.is_empty()).then(|| Stack::row(COMMENTS).gap(8).children(chips.collect()).into())
}

/// What a press at the comments asks for.
pub(crate) fn intent_action(comments: &[CommentChipView], intent: UiIntent) -> Option<FeatureAction> {
    let UiIntent::Choose { listbox: COMMENTS, index } = intent else { return None };
    let id = comments.get(index / 2)?.id;
    Some(if index % 2 == 0 { FeatureAction::ShowComment(id) } else { FeatureAction::RemoveComment(id) })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::{ViewProps, intent_action, view};

    #[test]
    fn each_comment_is_gone_to_and_taken_away_and_they_are_a_message_alone() {
        let chip =
            |id, name: &str, is_outdated| CommentChipView { id: CommentId(id), name: name.to_owned(), is_outdated };
        let mut props = ViewProps::new(None);
        assert!(!props.can_send(), "there is nothing to say");
        props.comments = vec![chip(4, "a.rs:1 · \"x\"", false), chip(7, "b.rs:2 · \"y\"", true)];
        assert!(props.can_send());
        view(&props).validate().unwrap();
        let pressed = |index| intent_action(&props, UiIntent::Choose { listbox: COMMENTS, index });
        let asked = [
            FeatureAction::ShowComment(CommentId(4)),
            FeatureAction::RemoveComment(CommentId(4)),
            FeatureAction::ShowComment(CommentId(7)),
            FeatureAction::RemoveComment(CommentId(7)),
        ];
        assert_eq!([0, 1, 2, 3].map(pressed), asked.map(Some));
        assert_eq!(pressed(4), None);
    }
}
