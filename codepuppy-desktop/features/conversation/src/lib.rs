//! Conversation page: draft, send and stop intents over the session projection.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::SessionId;
use codepuppy_ui::Node;

/// Submission state as projected by the session domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmissionState {
    Idle,
    Sending,
    /// The outcome is unknown and is being reconciled read-only.
    Reconciling,
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub session: Option<SessionId>,
    pub draft: String,
    pub submission: SubmissionState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    EditDraft(String),
    Send,
    Stop,
}

pub fn view(props: &ViewProps) -> Node {
    let mut children = vec![
        Node::Textbox {
            key: "conversation/composer",
            message: "conversation.composer.label",
            value: props.draft.clone(),
            preedit: None,
        },
        Node::Button {
            key: "conversation/send",
            message: "conversation.send",
            command: "conversation.send",
            enabled: props.submission == SubmissionState::Idle && !props.draft.trim().is_empty(),
        },
    ];
    if props.submission == SubmissionState::Reconciling {
        children.push(Node::Notice { key: "conversation/reconciling", message: "conversation.reconciling" });
    }
    Node::Column { key: "conversation/root", children }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn send_is_disabled_while_an_outcome_is_reconciled() {
        let tree =
            view(&ViewProps { session: None, draft: String::from("hi"), submission: SubmissionState::Reconciling });
        assert_eq!(tree.validate(), Ok(()));
        assert!(matches!(tree.find("conversation/send"), Some(Node::Button { enabled: false, .. })));
        assert!(tree.find("conversation/reconciling").is_some());
    }
}
