//! The subagents at work for the chat, over the composer: they go on after the turn that sent them out. And in the
//! chat of a subagent the way back to the one it works for.

use codepuppy_contracts::entities::SessionId;
use codepuppy_ui::components::{ApprovalProvenance, Button, CollapsibleGroup, DockLine, NodeKey, Status, StatusMark};
use codepuppy_ui::{ChoiceLabel, IconName, Message, Node, UiIntent, nodes};

use crate::FeatureAction;

/// What the button that opens a subagent says, with the place of that one.
const HELPERS: &str = "conversation/helpers";
/// The line with the way back, and what its button says.
const PARENT: &str = "conversation/parent";
/// The button that leads from a subagent to the chat it works for.
pub const TO_PARENT: &str = "conversation/parent-open";

/// The key of the card of the subagent that works in `session`.
pub fn helper_key(session: &SessionId) -> String {
    format!("{HELPERS}-{}", session.as_str())
}

/// A subagent at work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelperView {
    pub session: SessionId,
    /// What it was sent out to do; empty when nobody said.
    pub title: String,
    /// Whether it was asked to stop.
    pub is_stopping: bool,
}

/// The chat a subagent works for, or the subagent that does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParentView {
    pub session: SessionId,
    pub title: String,
}

/// The way back to the chat this one works for, and the subagents at work for it.
pub(crate) fn nodes(helpers: &[HelperView], parent: Option<&ParentView>) -> Vec<Node> {
    let back = parent.map(|parent| {
        let back = Button::ghost(TO_PARENT, Message::SubSessionBack).sm();
        // A name it does not have yet leaves what this chat is.
        let words = Some(parent.title.clone()).filter(|title| !title.is_empty());
        let line = DockLine::new(PARENT, words.map_or(Message::SubSession.into(), ChoiceLabel::from));
        line.action(back.press(UiIntent::Choose { listbox: PARENT, index: 0 })).into()
    });
    let card = |(place, helper): (usize, &HelperView)| {
        let key = helper_key(&helper.session);
        let open = Button::ghost(format!("{key}:open"), Message::SubSessionOpen).xs().icon(IconName::ArrowRight);
        CollapsibleGroup::new(key.clone(), Message::SubSession)
            .icon(IconName::Bot)
            .detail(helper.title.clone())
            .meta(nodes![StatusMark::new(format!("{key}:status"), Status::Running).pill()])
            .children(nodes![open.press(UiIntent::Choose { listbox: HELPERS, index: place })])
            .into()
    };
    back.into_iter().chain(helpers.iter().enumerate().map(card)).collect()
}

/// Which subagent asks, on the card of what it asks for.
pub(crate) fn source(key: impl Into<NodeKey>, source: Option<&String>) -> Option<Node> {
    source.map(|source| ApprovalProvenance::new(key, source.clone()).mark(IconName::Bot).into())
}

/// What a press on one of the cards, or on the way back, asks for.
pub(crate) fn intent_action(
    helpers: &[HelperView],
    parent: Option<&ParentView>,
    intent: UiIntent,
) -> Option<FeatureAction> {
    match intent {
        UiIntent::Choose { listbox: PARENT, .. } => {
            parent.map(|parent| FeatureAction::OpenChat(parent.session.clone()))
        }
        UiIntent::Choose { listbox: HELPERS, index } => {
            helpers.get(index).map(|helper| FeatureAction::OpenChat(helper.session.clone()))
        }
        _ => None,
    }
}
