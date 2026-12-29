//! The sign-in with the service of a connector in the words of its dialog, and which connector a step of a chat needs one
//! for.

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_extensions::called::{KnownConnector, waits_for_sign_in};
use codepuppy_extensions::sign_in::{AddressRefusal, ShownSignIn, SignInFault, SignInStage, SignInTo};
use codepuppy_extensions::standing::Standing;
use codepuppy_ui::{I18nCatalog, Locale, Message, Node};
use feature_conversation::StepSignIn;
use feature_customization::sign_in::{self, SignInStep, SignInView};

use super::customization::package_name;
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

/// What the connector is called: what its publisher has a page call it, or as its package. The user's own is called what
/// they call it.
fn name(to: &SignInTo, known: &ExtensionsView, locale: Locale) -> String {
    let (package, entry) = match to {
        SignInTo::Package(package, entry) => (package, entry),
        SignInTo::Written(name) => return name.clone(),
    };
    let row = known.package(&package.id, &package.scope);
    let mut parts = row.into_iter().flat_map(|row| &row.package.facts.components);
    let own = parts.find(|part| Some(&part.id) == entry.as_ref()).and_then(|part| part.title.clone());
    own.unwrap_or_else(|| package_name(known, &package.id, locale))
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
    sign_in::view(&SignInView { name: name(shown.to(), known, catalog.locale()), step }, catalog)
}

/// The connector the user signs in to so that a step of a chat in `folder` can go on, which failed of those called
/// `failed`.
pub(crate) fn of_step(failed: &[String], folder: &CanonicalDirectory, known: &ExtensionsView) -> Option<StepSignIn> {
    let connectors = known.packages.iter().flat_map(|row| {
        row.connectors.iter().filter_map(|connector| {
            Some(KnownConnector {
                of: Some((&row.package.key, &connector.entry_id)),
                project: row.package.project_path.as_ref(),
                name: connector.host_name.as_deref()?,
                standing: connector.standing,
            })
        })
    });
    let own = known.written.iter().map(|(name, state)| {
        let standing = Standing::of_written(true, state.in_folder(Some(folder.as_str())).0);
        KnownConnector { of: None, project: None, name, standing }
    });
    let meant = waits_for_sign_in(failed, folder, &connectors.chain(own).collect::<Vec<_>>())?;
    Some(match meant.of {
        Some((package, part)) => {
            let (package, scope) = (package.id.clone(), package.scope.clone());
            StepSignIn::Package { package, scope, part: part.to_owned() }
        }
        None => StepSignIn::Written(meant.name.to_owned()),
    })
}
