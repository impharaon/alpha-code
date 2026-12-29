//! The account a user is signed in to a connector with: its menu, where a connector without one has the button that tests
//! it (`installed-package-detail.tsx` of the released client).

use codepuppy_ui::components::{IconButton, Menu, MenuItem};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, IconName, Message, Node, UiIntent};

use crate::{FeatureAction, ItemRef, PART_TEST, ViewProps, list};

/// The connector a press asks something of the user's account with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountOf {
    /// The part with this id of an extension, or without one the first of it that waits for a sign-in.
    Package { item: ItemRef, part: Option<String> },
    /// The one the user wrote into the configuration under this name.
    Written(String),
}

/// The lists its entries are a choice of: which connector it is about is the index.
const CHANGE: &str = "customization/account-change";
const SIGN_OUT: &str = "customization/account-sign-out";

/// The menu of the connector `name` in the row `key`, which is at `at` in the list of all parts.
pub(crate) fn menu(say: &I18nCatalog, key: &str, name: &str, at: usize, is_busy: bool) -> Node {
    let label = say.filled(Message::ConnectorAccount, name);
    let more = IconButton::new(format!("{key}:account"), IconName::More, label).sm().busy(is_busy);
    let entries = [
        (Message::CustomizationTestConnection, PART_TEST),
        (Message::ConnectorAccountChange, CHANGE),
        (Message::AccountSignOut, SIGN_OUT),
    ];
    Menu::new(more).items(entries.map(|(words, list)| MenuItem::new(words).press((list, at)))).into()
}

/// What is wrong with a connector: what it `failed` at, and that its service did not confirm that it took back the account
/// from before. That stands there however the connector is, until the user sees to the account again.
pub(crate) fn trouble(say: &I18nCatalog, failed: Option<ChoiceLabel>, is_unconfirmed: bool) -> Option<ChoiceLabel> {
    let left = is_unconfirmed.then_some(Message::ConnectorAccountUnconfirmed);
    match (failed, left) {
        (Some(failed), Some(left)) => Some(format!("{} · {}", list::said(say, &failed), say.text(left)).into()),
        (failed, left) => failed.or(left.map(ChoiceLabel::from)),
    }
}

pub(crate) fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let UiIntent::Choose { listbox: list @ (CHANGE | SIGN_OUT), index } = intent else { return None };
    let (package, part) = props.part_at(index)?;
    let of = AccountOf::Package { item: package.item.clone(), part: Some(part.id.clone()) };
    Some(match list {
        CHANGE => FeatureAction::ChangeConnectorAccount(of),
        _ => FeatureAction::SignOutConnector(of),
    })
}
