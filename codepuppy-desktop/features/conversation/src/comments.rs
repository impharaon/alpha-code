//! What the user wrote on lines of the changes, over the message it goes along with and in the one it went with.

use codepuppy_contracts::session::{CommentId, SentComment};
use codepuppy_ui::components::{AttachmentChip, CommentCard};
use codepuppy_ui::{IconName, Message, Node, UiIntent};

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

/// The comments, one chip each.
pub(crate) fn chips(comments: &[CommentChipView]) -> Vec<Node> {
    let chips = comments.iter().enumerate().map(|(at, CommentChipView { name, is_outdated, .. })| {
        let key = format!("{COMMENTS}-{at}");
        AttachmentChip::new(key.clone(), name.clone())
            .small(IconName::Message)
            .detail(is_outdated.then_some(Message::ConversationCommentOutdated))
            .press(format!("{key}:open"), (COMMENTS, 2 * at))
            .remove(format!("{key}:remove"), Message::WorkspaceTurnCommentRemove, (COMMENTS, 2 * at + 1))
            .into()
    });
    chips.collect()
}

/// The comments that went with the message `key`, all of each.
pub(crate) fn cards<'a>(key: &str, comments: impl Iterator<Item = &'a SentComment>) -> Vec<Node> {
    let card = |(at, comment): (usize, &SentComment)| CommentCard::new(format!("{key}:comment-{at}"), comment.clone());
    comments.enumerate().map(card).map(Node::from).collect()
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
