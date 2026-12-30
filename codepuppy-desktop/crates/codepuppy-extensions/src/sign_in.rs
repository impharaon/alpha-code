//! One sign-in of the user with the service of a connector, from the press to its end: how far it is, what the user wants
//! of it meanwhile, and what helps once it came to nothing. Who carries it out and who shows it know of each other by
//! its [`SignInCourse`] alone.

use codepuppy_contracts::primitives::Redacted;

use crate::connector_failure::ConnectorFailure;

mod carried;
mod course;
mod dialog;

pub use self::carried::{SignInProgress, SignInSteps, SignInTurns};
pub use self::course::SignInCourse;
pub use self::dialog::{ShownSignIn, SignInDialog, SignInTo};

/// Why nobody is signed in (`CONNECTOR_AUTH_FAILURE_COPY` of `packages/ui-mac/src/renderer/extensions/package-copy.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInFault {
    /// The service does not take the client this app registered there.
    ClientInvalid,
    /// It does not know that client any more.
    ClientUnknown,
    Denied,
    Expired,
    /// Nothing answered that could sign anybody in, or it said something nobody knows.
    OutOfReach,
    /// The user never saw the page to sign in on.
    NoBrowser,
    /// The user finished it, and the connector asks for it as before.
    StillWanted,
}

impl SignInFault {
    /// The code it goes by where a user passes on what happened.
    const fn code(self) -> &'static str {
        match self {
            Self::ClientInvalid => "invalid_client",
            Self::ClientUnknown => "unrecognized_client_id",
            Self::Denied => "access_denied",
            Self::Expired => "expired",
            Self::OutOfReach => "transport",
            Self::NoBrowser => "browser",
            Self::StillWanted => "needs_auth",
        }
    }
}

/// A sign-in that came to nothing.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("nobody was signed in: {}", self.diagnosis())]
pub struct SignInFailure {
    pub fault: SignInFault,
    /// What the engine said of it. It is in its own words and not shown.
    said: String,
}

impl SignInFailure {
    pub const fn new(fault: SignInFault) -> Self {
        Self { fault, said: String::new() }
    }

    pub fn saying(fault: SignInFault, said: &str) -> Self {
        Self { fault, said: said.trim().to_owned() }
    }

    /// The end the engine tells in `words`. `None` for one that was given up, which is no failure.
    pub fn in_words(words: &str) -> Option<Self> {
        let (failure, said) = ConnectorFailure::split(words);
        let fault = match failure {
            Some(ConnectorFailure::Cancelled) => return None,
            Some(ConnectorFailure::ClientInvalid) => SignInFault::ClientInvalid,
            Some(ConnectorFailure::ClientUnknown) => SignInFault::ClientUnknown,
            Some(ConnectorFailure::Denied) => SignInFault::Denied,
            Some(ConnectorFailure::Expired) => SignInFault::Expired,
            _ => SignInFault::OutOfReach,
        };
        Some(Self::saying(fault, said))
    }

    /// Whether to try again helps only once this app is registered anew with the service.
    pub const fn wants_new_client(&self) -> bool {
        matches!(self.fault, SignInFault::ClientInvalid | SignInFault::ClientUnknown)
    }

    /// What somebody who can help is told: the code and what the engine said.
    pub fn diagnosis(&self) -> String {
        let code = self.fault.code();
        if self.said.is_empty() { code.to_owned() } else { format!("{code}: {}", self.said) }
    }
}

/// Why the address the browser ended at was not taken. The sign-in goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressRefusal {
    /// It is no address, or a part of one.
    NotWhole,
    OfAnother,
    /// The service gave nothing along that would sign anybody in.
    WithoutCode,
    Unsaid,
}

impl AddressRefusal {
    /// The reason the engine gives in `words` (`pasted` of `packages/core/src/oauth/redirect.ts`).
    pub fn in_words(words: &str) -> Self {
        match words {
            "Paste the full URL from the browser's address bar" => Self::NotWhole,
            "This URL belongs to a different sign-in" => Self::OfAnother,
            "The URL does not contain an authorization code" => Self::WithoutCode,
            _ => Self::Unsaid,
        }
    }
}

/// How far a sign-in is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SignInStage {
    /// The service is asked for its page.
    #[default]
    Begins,
    /// The user signs in in the browser.
    InBrowser {
        /// Whether the address the browser ended at can be handed in, for one that did not find its way back.
        takes_address: bool,
    },
    Failed(SignInFailure),
}

/// What the user wants of a sign-in that goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInWish {
    /// The page once more: it was closed, or never came.
    OpenAgain,
    /// This address is where the browser ended.
    HandIn(Redacted<String>),
    GiveUp,
}

/// One sign-in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignIn {
    stage: SignInStage,
    /// This app registers anew with the service: for another account, as it knows this client with the one it has, or
    /// because it does not take the client.
    is_anew: bool,
    wish: Option<SignInWish>,
    refused: Option<AddressRefusal>,
}

impl SignIn {
    /// One that takes the place of what the user is signed in with, which stays until this one is complete.
    pub fn anew() -> Self {
        Self { is_anew: true, ..Self::default() }
    }

    /// The same once more, after this one came to nothing.
    pub fn again(&self) -> Self {
        Self { is_anew: self.is_anew, ..Self::default() }
    }

    pub const fn is_anew(&self) -> bool {
        self.is_anew
    }

    pub const fn stage(&self) -> &SignInStage {
        &self.stage
    }

    /// Why the last address was not taken, until the user hands in another.
    pub const fn refused(&self) -> Option<AddressRefusal> {
        self.refused
    }

    /// The browser shows the page.
    pub fn is_shown(&mut self, takes_address: bool) {
        if self.stage == SignInStage::Begins {
            self.stage = SignInStage::InBrowser { takes_address };
        }
    }

    pub fn refuses(&mut self, why: AddressRefusal) {
        self.refused = Some(why);
    }

    pub fn fails(&mut self, failure: SignInFailure) {
        self.stage = SignInStage::Failed(failure);
    }

    /// Takes on what the user wants of it. Whether that is possible now: there is nothing to open or to hand in before
    /// the page is there, and one that is given up stays so.
    pub fn wants(&mut self, wish: SignInWish) -> bool {
        let is_possible = match (&wish, &self.stage) {
            _ if self.wish == Some(SignInWish::GiveUp) => false,
            (SignInWish::GiveUp, _) | (SignInWish::OpenAgain, SignInStage::InBrowser { .. }) => true,
            (SignInWish::HandIn(address), SignInStage::InBrowser { takes_address }) => {
                *takes_address && !address.expose_secret().trim().is_empty()
            }
            _ => false,
        };
        if is_possible {
            self.refused = None;
            self.wish = Some(wish);
        }
        is_possible
    }

    pub const fn has_wish(&self) -> bool {
        self.wish.is_some()
    }

    /// What the user wants of it next, once. That it is given up is said for good.
    pub fn next_wish(&mut self) -> Option<SignInWish> {
        if self.wish == Some(SignInWish::GiveUp) { self.wish.clone() } else { self.wish.take() }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The words are what the engine writes (`packages/core/src/mcp/oauth.ts`) and what the user passes on is what the
    /// released client puts on the clipboard.
    #[test]
    fn a_failure_goes_by_the_code_of_the_engine_and_only_a_refused_client_is_registered_anew() {
        for (words, fault, anew, passed_on) in [
            (
                "[codepuppy:invalid_client] The provider rejected this connector's OAuth client",
                SignInFault::ClientInvalid,
                true,
                "invalid_client: The provider rejected this connector's OAuth client",
            ),
            (
                "[codepuppy:unrecognized_client_id] unknown",
                SignInFault::ClientUnknown,
                true,
                "unrecognized_client_id: unknown",
            ),
            (
                "[codepuppy:access_denied] Authorization was denied",
                SignInFault::Denied,
                false,
                "access_denied: Authorization was denied",
            ),
            ("[codepuppy:expired] ", SignInFault::Expired, false, "expired"),
            ("[codepuppy:transport] HTTP 502", SignInFault::OutOfReach, false, "transport: HTTP 502"),
            // What nobody knows is not taken for a refusal.
            ("[codepuppy:dns|notes.example] ENOTFOUND", SignInFault::OutOfReach, false, "transport: ENOTFOUND"),
            (
                "Authorization failed (server_error)",
                SignInFault::OutOfReach,
                false,
                "transport: Authorization failed (server_error)",
            ),
            ("", SignInFault::OutOfReach, false, "transport"),
        ] {
            let failure = SignInFailure::in_words(words).unwrap();
            let told = (failure.fault, failure.wants_new_client(), failure.diagnosis());
            assert_eq!(told, (fault, anew, passed_on.to_owned()), "{words}");
        }
        assert_eq!(SignInFailure::in_words("[codepuppy:cancelled] Authorization was cancelled"), None);
    }

    #[test]
    fn an_address_is_taken_only_while_the_page_is_there_that_takes_one() {
        let address = |text: &str| SignInWish::HandIn(Redacted::new(text.to_owned()));
        let back = || address("http://127.0.0.1:1/callback?code=c&state=s");
        let mut sign_in = SignIn::default();
        assert!(!sign_in.wants(back()) && !sign_in.wants(SignInWish::OpenAgain), "there is no page yet");
        assert_eq!(sign_in.next_wish(), None);

        sign_in.is_shown(false);
        assert!(!sign_in.wants(back()), "its service takes none");
        let mut sign_in = SignIn::default();
        sign_in.is_shown(true);
        assert!(!sign_in.wants(address("  ")));
        assert!(sign_in.wants(back()));
        assert_eq!((sign_in.next_wish(), sign_in.next_wish()), (Some(back()), None), "once");
        sign_in.refuses(AddressRefusal::OfAnother);
        assert_eq!(sign_in.stage(), &SignInStage::InBrowser { takes_address: true }, "it goes on");
        assert_eq!(sign_in.refused(), Some(AddressRefusal::OfAnother));
        assert!(sign_in.wants(back()));
        assert_eq!(sign_in.refused(), None, "that was the one before");

        // One that is given up does nothing else any more, whatever is pressed after that.
        assert!(sign_in.wants(SignInWish::GiveUp) && !sign_in.wants(SignInWish::OpenAgain));
        assert_eq!([sign_in.next_wish(), sign_in.next_wish()], [Some(SignInWish::GiveUp), Some(SignInWish::GiveUp)]);
    }

    #[test]
    fn one_that_came_to_nothing_is_tried_again_as_what_the_user_wanted_it_to_be() {
        for sign_in in [SignIn::default(), SignIn::anew()] {
            let mut failed = sign_in.clone();
            failed.is_shown(true);
            failed.refuses(AddressRefusal::OfAnother);
            failed.fails(SignInFailure::new(SignInFault::Expired));
            assert_eq!(failed.again(), sign_in);
        }
    }

    #[test]
    fn why_an_address_was_not_taken_is_what_the_engine_says_of_it() {
        // The sentences stand there as they are here.
        let engine = include_str!("../../../../packages/core/src/oauth/redirect.ts");
        for (words, why) in [
            ("Paste the full URL from the browser's address bar", AddressRefusal::NotWhole),
            ("This URL belongs to a different sign-in", AddressRefusal::OfAnother),
            ("The URL does not contain an authorization code", AddressRefusal::WithoutCode),
        ] {
            assert!(engine.contains(&format!("new Error(\"{words}\")")), "{words}");
            assert_eq!(AddressRefusal::in_words(words), why);
        }
        assert_eq!(AddressRefusal::in_words("Integration attempt not found"), AddressRefusal::Unsaid);
    }
}
