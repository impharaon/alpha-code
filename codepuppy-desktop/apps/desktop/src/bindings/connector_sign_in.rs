//! The sign-in with the service of a connector in the words of its dialog.

use codepuppy_extensions::sign_in::{AddressRefusal, SignInFault, SignInStage};
use codepuppy_ui::{I18nCatalog, Locale, Message, Node};
use feature_customization::sign_in::{self, SignInStep, SignInView};

use super::customization::package_name;
use crate::application::ShownSignIn;
use crate::application::extensions_host::ExtensionsView;

/// Why nobody is signed in.
pub(crate) const fn fault_words(fault: SignInFault) -> Message {
    match fault {
        SignInFault::ClientInvalid => Message::SignInClientInvalid,
        SignInFault::ClientUnknown => Message::SignInClientUnknown,
        SignInFault::Denied => Message::SignInDenied,
        SignInFault::Expired => Message::SignInExpired,
        SignInFault::OutOfReach => Message::SignInOutOfReach,
        SignInFault::NoBrowser => Message::AccountBrowserFailed,
        SignInFault::StillWanted => Message::SignInStillWanted,
    }
}

const fn refusal_words(why: AddressRefusal) -> Message {
    match why {
        AddressRefusal::NotWhole => Message::SignInAddressNotWhole,
        AddressRefusal::OfAnother => Message::SignInAddressOfAnother,
        AddressRefusal::WithoutCode => Message::SignInAddressWithoutCode,
        AddressRefusal::Unsaid => Message::SignInAddressNotTaken,
    }
}

/// What the connector is called: what its publisher has a page call it, or as its package.
fn name(shown: &ShownSignIn, known: &ExtensionsView, locale: Locale) -> String {
    let row = known.package(&shown.item().id, &shown.item().scope);
    let mut parts = row.into_iter().flat_map(|row| &row.package.facts.components);
    let own = parts.find(|part| Some(part.id.as_str()) == shown.part()).and_then(|part| part.title.clone());
    own.unwrap_or_else(|| package_name(known, &shown.item().id, locale))
}

/// The dialog of the sign-in a window shows.
pub(crate) fn view(shown: &ShownSignIn, known: &ExtensionsView, catalog: &I18nCatalog) -> Node {
    let now = shown.now();
    let step = match now.stage() {
        SignInStage::Begins => SignInStep::Begins,
        SignInStage::InBrowser { takes_address } => SignInStep::InBrowser {
            takes_address: *takes_address,
            address: shown.typed().to_owned(),
            refused: now.refused().map(refusal_words),
        },
        SignInStage::Failed(failure) => SignInStep::Failed {
            why: fault_words(failure.fault),
            wants_new_client: failure.wants_new_client(),
            is_copied: shown.is_copied(),
        },
    };
    sign_in::view(&SignInView { name: name(shown, known, catalog.locale()), step }, catalog)
}
