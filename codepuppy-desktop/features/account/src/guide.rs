//! The guide of somebody who opens the application for the first time: sign in, choose a model, open a project. It
//! shows how far that is, and its button does what comes next.

use codepuppy_ui::components::{Align, Button, Guide, GuideStep, GuideStepState, InlineNotice, Size, Stack, Text};
use codepuppy_ui::{ChoiceLabel, Command, Message, Node, Tone, UiIntent, nodes};

use crate::{AccountViewState, CANCEL_SIGN_IN_COMMAND, FeatureAction, ViewProps, sign_in_code};

/// Key of the card.
pub const GUIDE: &str = "guide/welcome";
/// Keys of its buttons: one of the first three is there, and the last one always.
pub const SIGN_IN: &str = "guide/sign-in";
pub const CANCEL: &str = "guide/cancel";
pub const GO_ON: &str = "guide/go-on";
pub const SKIP: &str = "guide/skip";
/// Key of why the last press failed.
pub const FAILED: &str = "guide/failed";

const GO_ON_COMMAND: &str = "guide.go-on";
const SKIP_COMMAND: &str = "guide.skip";

/// What a press on the guide asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuideAction {
    /// The same as a control of the page asks for.
    Account(FeatureAction),
    /// On to the models: the guide is over.
    GoOn,
    /// The user finds the way alone.
    Skip,
}

/// What `intent` asks for, or `None` when it does not apply to what the guide shows of `account`.
pub fn intent_action(account: &ViewProps, intent: UiIntent) -> Option<GuideAction> {
    let UiIntent::Command(id) = intent else { return None };
    match &account.state {
        _ if id == SKIP_COMMAND => Some(GuideAction::Skip),
        AccountViewState::SignedIn(_) => (id == GO_ON_COMMAND).then_some(GuideAction::GoOn),
        AccountViewState::SigningInPkce { .. } => {
            (id == CANCEL_SIGN_IN_COMMAND).then_some(GuideAction::Account(FeatureAction::CancelSignIn))
        }
        AccountViewState::SignedOut | AccountViewState::Unread => {
            let signs_in = Command::from_id_str(id) == Some(Command::AccountSignIn);
            signs_in.then_some(GuideAction::Account(FeatureAction::SignIn(account.edition)))
        }
        AccountViewState::Reading => None,
    }
}

/// The guide over the page, with why the last press `failed`: the page that says so otherwise is behind it. It is not
/// there while nobody knows who is signed in, which is not nobody.
pub fn view(account: &ViewProps, failed: Option<ChoiceLabel>) -> Option<Node> {
    use GuideStepState::{Done, Later, Now};

    let sign_in = || Button::primary(SIGN_IN, Message::AccountSignInShort).press(Command::AccountSignIn);
    let (steps, said, button) = match &account.state {
        AccountViewState::Reading => return None,
        AccountViewState::SignedOut | AccountViewState::Unread => ([Now, Later], Vec::new(), sign_in()),
        AccountViewState::SigningInPkce { state_hint } => {
            let waits = Text::new("guide/waiting", Message::AccountPkceWaiting).muted().into();
            let waits = std::iter::once(waits).chain(sign_in_code("guide", state_hint)).collect();
            let waits = Stack::column("guide/waits").align(Align::Center).children(waits).into();
            let cancel = Button::new(CANCEL, Message::AccountPkceCancel).press(CANCEL_SIGN_IN_COMMAND);
            ([Now, Later], vec![waits], cancel)
        }
        AccountViewState::SignedIn(_) => {
            ([Done, Now], Vec::new(), Button::primary(GO_ON, Message::GuideGoOn).press(GO_ON_COMMAND))
        }
    };
    let [first, second] = steps;
    let steps = vec![
        GuideStep::new(Message::GuideSignIn, first),
        GuideStep::new(Message::GuideModel, second),
        GuideStep::new(Message::GuideProject, Later),
    ];
    let failed = failed.map(|failed| InlineNotice::new(FAILED, Tone::Danger, failed).into());
    let skip = Button::ghost(SKIP, Message::GuideSkip).sm().press(SKIP_COMMAND);
    let guide = Guide::new(GUIDE, Message::GuideTitle, steps).description(Message::GuideWords).close(SKIP_COMMAND);
    let said = failed.into_iter().chain(said).collect();
    Some(guide.children(said).footer(nodes![button.size(Size::Lg).wide(), skip]).into())
}
