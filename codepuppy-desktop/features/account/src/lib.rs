//! Account page: sign-in state and sign-in/out intents. It never sees credentials.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::AccountId;
use codepuppy_ui::Node;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub account: Option<AccountId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    SignIn,
    SignOut,
}

pub fn view(props: &ViewProps) -> Node {
    let child = match &props.account {
        Some(account) => Node::Text { key: "account/identity", text: account.to_string() },
        None => Node::Button {
            key: "account/sign-in",
            message: "account.sign-in",
            command: "account.sign-in",
            enabled: true,
        },
    };
    Node::Column { key: "account/root", children: vec![child] }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn signed_out_shows_the_sign_in_button() {
        let tree = view(&ViewProps { account: None });
        assert_eq!(tree.validate(), Ok(()));
        assert!(tree.find("account/sign-in").is_some());
    }
}
