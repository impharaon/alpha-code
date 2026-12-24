//! The window of the website's pages about the account: the wallet, the plans and the account itself. The
//! website has them drawn there; the window has the place for them, and says it when none came.

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_ui::components::{Phase, Stack, async_boundary};
use codepuppy_ui::{Message, Node, UiIntent};

use crate::{FeatureAction, REAUTH_COMMAND, WebPage, sign_in_over};

/// Key of the place the page is drawn in.
pub const WALLET_VIEW_KEY: &str = "account/wallet-view";
/// Command id of the button that asks for the page once more.
pub const AGAIN_COMMAND: &str = "account.wallet.again";

/// Why the page that was asked for last is not there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WalletTrouble {
    /// It could not be opened, and why.
    Failed(Message),
    /// The website does not take the sign-in of the account any more.
    SignInOver,
}

/// What the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalletProps {
    /// The page that was asked for last, and the account it is about.
    pub page: WebPage,
    pub epoch: AccountEpoch,
    pub trouble: Option<WalletTrouble>,
    /// A page is there, from before the trouble if there is any.
    pub has_page: bool,
    /// The account has to sign in before a page comes.
    pub needs_sign_in: bool,
}

/// Until the page is there its place is empty.
pub fn view(props: &WalletProps) -> Node {
    let trouble = props.trouble.map(|trouble| {
        let said = match trouble {
            WalletTrouble::Failed(reason) => {
                async_boundary("wallet/page", Phase::Failed(reason.into(), Some(AGAIN_COMMAND.into())), Vec::new)
            }
            WalletTrouble::SignInOver => sign_in_over("wallet/reauth"),
        };
        Stack::column("wallet/trouble").padding([16, 16, 16, 16]).child(said).into()
    });
    let place = (props.trouble.is_none() || props.has_page).then_some(Node::NativePage { key: WALLET_VIEW_KEY });
    Stack::column("wallet/window").gap(0).grow().children(trouble.into_iter().chain(place).collect()).into()
}

/// What a press in the window asks for, or `None` when nothing of it is shown.
pub fn intent_action(props: &WalletProps, intent: UiIntent) -> Option<FeatureAction> {
    let WalletProps { page, epoch, .. } = *props;
    match (intent, props.trouble?) {
        // What failed was the sign-in then.
        (UiIntent::Command(AGAIN_COMMAND), WalletTrouble::Failed(_)) if props.needs_sign_in => {
            Some(FeatureAction::Reauthenticate { epoch })
        }
        (UiIntent::Command(AGAIN_COMMAND), WalletTrouble::Failed(_)) => Some(FeatureAction::OpenWeb { page, epoch }),
        (UiIntent::Command(REAUTH_COMMAND), WalletTrouble::SignInOver) => Some(FeatureAction::Reauthenticate { epoch }),
        _ => None,
    }
}
