//! Account page: the sign-in state, the account's region, connection, membership, balance and
//! cloud tasks, and the sign-in, sign-out, switch, refresh and wallet intents. It never sees
//! credentials; the account domain signs in, refreshes and signs out.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{AccountEpoch, AccountId};
use codepuppy_contracts::primitives::MoneyMinor;
use codepuppy_ui::{Choice, ChoiceLabel, Command, Message, Node, Tone, UiIntent, format_money};

const EDITION_KEY: &str = "account/edition";
/// Command id of the cancel button while the browser sign-in is open.
pub const CANCEL_SIGN_IN_COMMAND: &str = "account.sign-in.cancel";
/// Command id of the switch-account button.
pub const SWITCH_ACCOUNT_COMMAND: &str = "account.switch";
/// Command id of the sign-in-again button shown when the sign-in has expired.
pub const REAUTH_COMMAND: &str = "account.reauth";
/// Command id of the button that reads the account's status and cloud tasks again.
pub const REFRESH_COMMAND: &str = "account.refresh";
/// Command id of the button that opens the wallet.
pub const OPEN_WALLET_COMMAND: &str = "account.wallet.open";
/// Command id of the button that closes it.
pub const CLOSE_WALLET_COMMAND: &str = "account.wallet.close";
/// Key of the place the page of the open wallet is drawn in.
pub const WALLET_VIEW_KEY: &str = "account/wallet-view";

/// The service region an account belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AccountEditionChoice {
    #[default]
    Cn,
    Intl,
}

impl AccountEditionChoice {
    pub const ALL: [AccountEditionChoice; 2] = [AccountEditionChoice::Cn, AccountEditionChoice::Intl];

    pub const fn message(self) -> Message {
        match self {
            Self::Cn => Message::AccountEditionCn,
            Self::Intl => Message::AccountEditionIntl,
        }
    }

    const fn option_key(self) -> &'static str {
        match self {
            Self::Cn => "account/edition-cn",
            Self::Intl => "account/edition-intl",
        }
    }
}

/// How model requests reach the provider for this account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccountRouteChoice {
    PlatformRelay,
    Direct,
}

impl AccountRouteChoice {
    pub const fn message(self) -> Message {
        match self {
            Self::PlatformRelay => Message::AccountRouteRelay,
            Self::Direct => Message::AccountRouteDirect,
        }
    }
}

/// The membership state the account service reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccountMembershipBadge {
    Active,
    /// Lapsed but still honoured for a grace period.
    Grace,
    Suspended,
    None,
}

impl AccountMembershipBadge {
    pub const fn message(self) -> Message {
        match self {
            Self::Active => Message::AccountMembershipActive,
            Self::Grace => Message::AccountMembershipGrace,
            Self::Suspended => Message::AccountMembershipSuspended,
            Self::None => Message::AccountMembershipNone,
        }
    }

    pub const fn tone(self) -> Tone {
        match self {
            Self::Active => Tone::Success,
            Self::Grace => Tone::Warning,
            Self::Suspended => Tone::Danger,
            Self::None => Tone::Neutral,
        }
    }
}

/// What the account domain reports about the sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountViewState {
    SignedOut,
    /// The browser sign-in is open; `state_hint` is the short code the browser page shows, so the
    /// user can tell it is their sign-in.
    SigningInPkce {
        state_hint: String,
    },
    SignedIn {
        account_id: AccountId,
        /// The account epoch this view shows; actions carry it so a stale press is dropped.
        epoch: AccountEpoch,
        display_name: String,
        /// The contact as the account service masks it (`j***@example.com`); shown as is.
        masked_contact: String,
        edition_label: AccountEditionChoice,
        route_mode: AccountRouteChoice,
        membership: AccountMembershipBadge,
        /// `None` while the balance is unknown.
        balance: Option<MoneyMinor>,
        /// The sign-in has expired and must be renewed in the browser.
        reauth_required: bool,
    },
}

/// Where a cloud task of the account stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CloudRunBadge {
    /// Sent, queued or held up in the cloud; it does not run now, as far as is known.
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl CloudRunBadge {
    pub const fn message(self) -> Message {
        match self {
            Self::Pending => Message::AutomationRunPending,
            Self::Running => Message::AutomationRunRunning,
            Self::Succeeded => Message::AutomationRunSucceeded,
            Self::Failed => Message::AutomationRunFailed,
            Self::Cancelled => Message::AutomationRunCancelled,
        }
    }

    pub const fn tone(self) -> Tone {
        match self {
            Self::Pending | Self::Cancelled => Tone::Neutral,
            Self::Running => Tone::Info,
            Self::Succeeded => Tone::Success,
            Self::Failed => Tone::Danger,
        }
    }
}

/// One cloud task of the account shown. Tasks of an earlier account are never among them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudRunSummary {
    /// The number the cloud knows the task by.
    pub reference: String,
    pub badge: CloudRunBadge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub state: AccountViewState,
    /// Cloud tasks of the signed-in account, newest first.
    pub cloud_runs: Vec<CloudRunSummary>,
    /// The address of the wallet that is open and signed in for this account.
    pub wallet: Option<String>,
    /// The region the next sign-in uses.
    pub edition: AccountEditionChoice,
    /// Manual service endpoints are in effect.
    pub manual_endpoints: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    ChooseEdition(AccountEditionChoice),
    /// Open the browser sign-in for `edition`.
    SignIn(AccountEditionChoice),
    CancelSignIn,
    /// Close the wallet the window shows.
    CloseWallet,
    SignOut {
        epoch: AccountEpoch,
    },
    SwitchAccount {
        epoch: AccountEpoch,
    },
    Reauthenticate {
        epoch: AccountEpoch,
    },
    /// Read membership, balance and cloud tasks again.
    RefreshAccount {
        epoch: AccountEpoch,
    },
    OpenWallet {
        epoch: AccountEpoch,
    },
}

/// The keys of one cloud task row.
struct CloudSlot {
    row: &'static str,
    reference: &'static str,
    status: &'static str,
}

macro_rules! cloud_slots {
    ($count:literal: $($n:literal)*) => {
        const CLOUD_SLOTS: [CloudSlot; $count] = [$(CloudSlot {
            row: concat!("account/cloud-run-", $n),
            reference: concat!("account/cloud-run-", $n, "-reference"),
            status: concat!("account/cloud-run-", $n, "-status"),
        },)*];
    };
}

cloud_slots!(20: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19);

fn endpoints_status(manual: bool) -> Node {
    if manual {
        Node::Alert { key: "account/endpoints", message: Message::SettingsEndpointsManual.key() }
    } else {
        Node::Notice { key: "account/endpoints", message: Message::SettingsEndpointsDefault.key() }
    }
}

fn button(key: &'static str, message: Message, command: &'static str) -> Node {
    Node::Button { key, message: message.key(), command, enabled: true }
}

fn signed_out(edition: AccountEditionChoice) -> Vec<Node> {
    vec![
        Node::Notice { key: "account/signed-out", message: Message::AccountSignedOutPrompt.key() },
        Node::Listbox {
            key: EDITION_KEY,
            message: Message::AccountEditionLabel.key(),
            choices: AccountEditionChoice::ALL
                .into_iter()
                .map(|choice| Choice::message(choice.option_key(), choice.message().key(), choice == edition, true))
                .collect(),
        },
        button("account/sign-in", Message::AccountSignIn, Command::AccountSignIn.id_str()),
    ]
}

fn signing_in(state_hint: &str) -> Vec<Node> {
    let mut nodes = vec![Node::Notice { key: "account/pkce-waiting", message: Message::AccountPkceWaiting.key() }];
    if !state_hint.trim().is_empty() {
        nodes.push(Node::TextInput {
            key: "account/pkce-hint",
            label_message: Message::AccountPkceHint.key(),
            value: state_hint.to_owned(),
            placeholder_message: Message::AccountPkceHint.key(),
            editable: false,
        });
    }
    nodes.push(button("account/pkce-cancel", Message::AccountPkceCancel, CANCEL_SIGN_IN_COMMAND));
    nodes
}

/// The account's cloud tasks. The list says how many there are when it shows only the newest.
fn cloud_tasks(runs: &[CloudRunSummary]) -> Node {
    let title_message = Message::AccountCloudTasksLabel.key();
    let rows = runs.iter().zip(CLOUD_SLOTS.iter()).map(|(run, slot)| Node::Row {
        key: slot.row,
        children: vec![
            Node::Text { key: slot.reference, text: run.reference.clone() },
            Node::Badge {
                key: slot.status,
                tone: run.badge.tone(),
                label: ChoiceLabel::Message(run.badge.message().key()),
            },
        ],
    });
    let content = if runs.is_empty() {
        Node::Notice { key: "account/cloud-empty", message: Message::AccountCloudEmpty.key() }
    } else {
        Node::VirtualList {
            key: "account/cloud-runs",
            label_message: title_message,
            total_count: runs.len(),
            viewport_start: 0,
            items: rows.collect(),
        }
    };
    Node::Section { key: "account/cloud", title_message, children: vec![content] }
}

#[allow(clippy::too_many_arguments, reason = "one signed-in card is these facts together")]
fn signed_in(
    display_name: &str,
    masked_contact: &str,
    edition: AccountEditionChoice,
    route: AccountRouteChoice,
    membership: AccountMembershipBadge,
    balance: Option<&MoneyMinor>,
    reauth_required: bool,
) -> Vec<Node> {
    let mut nodes = Vec::new();
    if reauth_required {
        nodes.push(Node::Alert { key: "account/reauth-required", message: Message::AccountReauthRequired.key() });
        nodes.push(button("account/reauth", Message::AccountReauth, REAUTH_COMMAND));
    }
    nodes.push(Node::Section {
        key: "account/identity",
        title_message: Message::AccountIdentityLabel.key(),
        children: vec![
            Node::Text { key: "account/display-name", text: display_name.to_owned() },
            Node::Text { key: "account/contact", text: masked_contact.to_owned() },
        ],
    });
    nodes.push(Node::Row {
        key: "account/pills",
        children: vec![
            Node::Badge {
                key: "account/edition-badge",
                tone: Tone::Info,
                label: ChoiceLabel::Message(edition.message().key()),
            },
            Node::Badge {
                key: "account/route-badge",
                tone: Tone::Neutral,
                label: ChoiceLabel::Message(route.message().key()),
            },
            Node::Badge {
                key: "account/membership",
                tone: membership.tone(),
                label: ChoiceLabel::Message(membership.message().key()),
            },
        ],
    });
    nodes.push(Node::TextInput {
        key: "account/balance",
        label_message: Message::AccountBalanceLabel.key(),
        value: balance.map(format_money).unwrap_or_default(),
        placeholder_message: Message::AccountBalanceUnknown.key(),
        editable: false,
    });
    nodes.push(Node::Row {
        key: "account/actions",
        children: vec![
            button("account/refresh", Message::AccountRefresh, REFRESH_COMMAND),
            button("account/wallet", Message::AccountWalletOpen, OPEN_WALLET_COMMAND),
            button("account/switch", Message::AccountSwitch, SWITCH_ACCOUNT_COMMAND),
            button("account/sign-out", Message::AccountSignOut, Command::AccountSignOut.id_str()),
        ],
    });
    nodes
}

/// The open wallet: where it is, and the place for its page.
fn open_wallet(address: &str) -> Node {
    Node::Section {
        key: "account/wallet-session",
        title_message: Message::AccountWalletOpen.key(),
        children: vec![
            Node::Row {
                key: "account/wallet-actions",
                children: vec![
                    Node::Text { key: "account/wallet-address", text: address.to_owned() },
                    button("account/wallet-close", Message::AccountWalletClose, CLOSE_WALLET_COMMAND),
                ],
            },
            Node::NativeRegion { key: WALLET_VIEW_KEY },
        ],
    }
}

pub fn view(props: &ViewProps) -> Node {
    let mut children = vec![Node::Heading { key: "account/title", message: Message::AccountTitle.key() }];
    children.extend(match &props.state {
        AccountViewState::SignedOut => signed_out(props.edition),
        AccountViewState::SigningInPkce { state_hint } => signing_in(state_hint),
        AccountViewState::SignedIn {
            display_name,
            masked_contact,
            edition_label,
            route_mode,
            membership,
            balance,
            reauth_required,
            ..
        } => signed_in(
            display_name,
            masked_contact,
            *edition_label,
            *route_mode,
            *membership,
            balance.as_ref(),
            *reauth_required,
        ),
    });
    if matches!(props.state, AccountViewState::SignedIn { .. }) {
        children.extend(props.wallet.as_deref().map(open_wallet));
        children.push(cloud_tasks(&props.cloud_runs));
    }
    children.push(endpoints_status(props.manual_endpoints));
    Node::Column { key: "account/root", children }
}

/// The page action a rendered control asks for, or `None` when the intent is not this page's
/// or does not apply to the state shown.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    match (&props.state, intent) {
        (AccountViewState::SignedOut, UiIntent::Choose { listbox: EDITION_KEY, index }) => {
            AccountEditionChoice::ALL.get(index).copied().map(FeatureAction::ChooseEdition)
        }
        (AccountViewState::SignedOut, UiIntent::Command(id))
            if Command::from_id_str(id) == Some(Command::AccountSignIn) =>
        {
            Some(FeatureAction::SignIn(props.edition))
        }
        (AccountViewState::SigningInPkce { .. }, UiIntent::Command(CANCEL_SIGN_IN_COMMAND)) => {
            Some(FeatureAction::CancelSignIn)
        }
        (AccountViewState::SignedIn { epoch, reauth_required, .. }, UiIntent::Command(id)) => {
            let epoch = *epoch;
            match id {
                SWITCH_ACCOUNT_COMMAND => Some(FeatureAction::SwitchAccount { epoch }),
                REFRESH_COMMAND => Some(FeatureAction::RefreshAccount { epoch }),
                OPEN_WALLET_COMMAND => Some(FeatureAction::OpenWallet { epoch }),
                CLOSE_WALLET_COMMAND => props.wallet.is_some().then_some(FeatureAction::CloseWallet),
                REAUTH_COMMAND => reauth_required.then_some(FeatureAction::Reauthenticate { epoch }),
                _ => (Command::from_id_str(id) == Some(Command::AccountSignOut))
                    .then_some(FeatureAction::SignOut { epoch }),
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
