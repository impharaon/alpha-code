//! What a window shows of the sign-ins it asked for, over whichever page that was: the last one alone, from the press
//! until it is over. One that came to nothing says why until the user leaves it.

use codepuppy_contracts::primitives::Redacted;

use super::{SignIn, SignInCourse, SignInStage, SignInWish};
use crate::connection::{AuthorizationFailure, ConnectorOf};
use crate::key::PackageKey;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignInDialog(Option<ShownSignIn>);

/// Which connector the user asks something of their account with.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SignInTo {
    /// The one with this id of a package, or without one the first of it that waits for a sign-in.
    Package(PackageKey, Option<String>),
    /// The one they wrote into the configuration under this name.
    Written(String),
}

impl From<&ConnectorOf> for SignInTo {
    fn from(of: &ConnectorOf) -> Self {
        match of {
            ConnectorOf::Package { package, entry, .. } => Self::Package(package.clone(), Some(entry.clone())),
            ConnectorOf::Written { name, .. } => Self::Written(name.clone()),
        }
    }
}

/// The sign-in a window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownSignIn {
    /// The press it began with.
    press: u64,
    /// Which one it is for, as far as that is known.
    to: SignInTo,
    course: SignInCourse,
    /// What the window typed of the address the browser ended at.
    typed: Redacted<String>,
    /// Why it failed is on the clipboard.
    is_copied: bool,
}

impl ShownSignIn {
    pub const fn to(&self) -> &SignInTo {
        &self.to
    }

    /// How it goes.
    pub fn now(&self) -> SignIn {
        self.course.now()
    }

    pub fn typed(&self) -> &str {
        self.typed.expose_secret()
    }

    pub const fn is_copied(&self) -> bool {
        self.is_copied
    }
}

impl SignInDialog {
    pub const fn shown(&self) -> Option<&ShownSignIn> {
        self.0.as_ref()
    }

    /// The `press` of the window asks for a sign-in, which goes as `course` says. The one it showed before is given up.
    pub fn begin(&mut self, press: u64, to: SignInTo, course: SignInCourse) {
        self.leave();
        let typed = Redacted::new(String::new());
        self.0 = Some(ShownSignIn { press, to, course, typed, is_copied: false });
    }

    /// Gives up the one it shows, and shows it no longer.
    pub fn leave(&mut self) {
        if let Some(left) = self.0.take() {
            left.course.ask(SignInWish::GiveUp);
        }
    }

    /// The one of `press` is with this connector.
    pub fn is_with(&mut self, press: u64, of: &ConnectorOf) {
        if let Some(shown) = self.of(press) {
            shown.to = of.into();
        }
    }

    /// The one of `press` came to nothing. The user is told why, unless they gave it up themselves.
    pub fn fail(&mut self, press: u64, failure: AuthorizationFailure) {
        if let (AuthorizationFailure::Failed(failure), Some(shown)) = (failure, self.of(press)) {
            shown.course.tell(|sign_in| sign_in.fails(failure));
        }
    }

    /// Everything that was asked for with `press` is over.
    pub fn end(&mut self, press: u64) {
        self.0.take_if(|shown| shown.press == press && !matches!(shown.now().stage(), SignInStage::Failed(_)));
    }

    /// The window typed `text` as the address the browser ended at.
    pub fn type_address(&mut self, text: String) {
        if let Some(shown) = &mut self.0 {
            shown.typed = Redacted::new(text);
        }
    }

    /// The address it typed is where the browser ended.
    pub fn hand_in(&self) {
        if let Some(shown) = &self.0 {
            shown.course.ask(SignInWish::HandIn(shown.typed.clone()));
        }
    }

    pub fn open_again(&self) {
        if let Some(shown) = &self.0 {
            shown.course.ask(SignInWish::OpenAgain);
        }
    }

    /// What somebody who can help is told of the one that failed.
    pub fn diagnosis(&self) -> Option<String> {
        let now = self.0.as_ref()?.now();
        let SignInStage::Failed(failure) = now.stage() else { return None };
        Some(failure.diagnosis())
    }

    /// The clipboard took that, or not.
    pub fn copied(&mut self, is_copied: bool) {
        if let Some(shown) = &mut self.0 {
            shown.is_copied = is_copied;
        }
    }

    /// The one that takes the place of the one that failed, with whom it is: the same once more or, where it `is_anew`,
    /// one this app registers anew for.
    pub fn once_more(&self, is_anew: bool) -> Option<(SignInTo, SignIn)> {
        let shown = self.0.as_ref()?;
        let now = shown.now();
        let is_over = matches!(now.stage(), SignInStage::Failed(_));
        let next = if is_anew { SignIn::anew() } else { now.again() };
        is_over.then(|| (shown.to.clone(), next))
    }

    /// Whether the one it shows went on since this was asked last.
    pub fn take_news(&self) -> bool {
        self.0.as_ref().is_some_and(|shown| shown.course.take_news())
    }

    fn of(&mut self, press: u64) -> Option<&mut ShownSignIn> {
        self.0.as_mut().filter(|shown| shown.press == press)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::time::Duration;

    use codepuppy_contracts::entities::{InstallScope, PackageId};

    use super::*;
    use crate::definition::LoginNeed;
    use crate::sign_in::{SignInFailure, SignInFault};

    fn notes() -> PackageKey {
        PackageKey { id: PackageId::new("acme:notes").unwrap(), scope: InstallScope::Global }
    }

    fn part(entry: &str) -> ConnectorOf {
        let login = LoginNeed { service_id: entry.to_owned(), server_url: String::from("https://notes.example/mcp") };
        ConnectorOf::Package { package: notes(), entry: entry.to_owned(), login }
    }

    fn to(entry: Option<&str>) -> SignInTo {
        SignInTo::Package(notes(), entry.map(str::to_owned))
    }

    fn asked(dialog: &mut SignInDialog, press: u64, sign_in: SignIn) -> SignInCourse {
        let course = SignInCourse::new(sign_in, || {});
        dialog.begin(press, to(None), course.clone());
        course
    }

    fn wants(course: &SignInCourse) -> Option<SignInWish> {
        course.wait(Duration::ZERO)
    }

    const fn expired() -> AuthorizationFailure {
        AuthorizationFailure::Failed(SignInFailure::new(SignInFault::Expired))
    }

    #[test]
    fn a_window_shows_the_last_one_it_asked_for_and_hears_nothing_more_of_the_one_before() {
        let mut dialog = SignInDialog::default();
        let first = asked(&mut dialog, 1, SignIn::default());
        dialog.is_with(1, &part("mcp:notes"));
        assert_eq!(dialog.shown().unwrap().to(), &to(Some("mcp:notes")));
        dialog.type_address(String::from("http://127.0.0.1:1/callback?code=c"));

        let second = asked(&mut dialog, 2, SignIn::anew());
        assert_eq!((wants(&first), wants(&second)), (Some(SignInWish::GiveUp), None));
        let shown = dialog.shown().unwrap();
        assert_eq!((shown.typed(), shown.now().is_anew()), ("", true), "nothing of the first is left");
        // The first comes to its end only now.
        dialog.is_with(1, &part("mcp:docs"));
        dialog.fail(1, expired());
        dialog.end(1);
        let shown = dialog.shown().expect("the second goes on");
        assert_eq!((shown.to(), shown.now()), (&to(None), SignIn::anew()));
        assert!(!dialog.take_news());

        dialog.end(2);
        assert_eq!((dialog.shown(), wants(&second)), (None, None), "it is over, and nobody gave it up");
    }

    #[test]
    fn one_that_failed_says_so_until_the_user_leaves_it_and_can_be_had_once_more() {
        for (sign_in, is_anew, next) in [
            (SignIn::default(), false, SignIn::default()),
            (SignIn::default(), true, SignIn::anew()),
            // The user wanted another account, and wants it still.
            (SignIn::anew(), false, SignIn::anew()),
        ] {
            let mut dialog = SignInDialog::default();
            let course = asked(&mut dialog, 1, sign_in);
            dialog.is_with(1, &part("mcp:notes"));
            assert_eq!((dialog.once_more(is_anew), dialog.diagnosis()), (None, None), "it goes on");
            dialog.fail(1, expired());
            dialog.end(1);
            assert_eq!((dialog.take_news(), dialog.diagnosis().as_deref()), (true, Some("expired")));
            dialog.copied(true);
            assert!(dialog.shown().unwrap().is_copied());
            assert_eq!(dialog.once_more(is_anew), Some((to(Some("mcp:notes")), next)));
            dialog.leave();
            assert_eq!((dialog.shown(), wants(&course)), (None, Some(SignInWish::GiveUp)));
        }
    }

    #[test]
    fn one_the_user_gave_up_or_that_nothing_can_come_of_ends_without_a_word() {
        let mut dialog = SignInDialog::default();
        asked(&mut dialog, 1, SignIn::default());
        dialog.fail(1, AuthorizationFailure::Cancelled);
        assert!(!dialog.take_news());
        dialog.end(1);
        assert_eq!(dialog.shown(), None);
    }

    #[test]
    fn what_the_user_wants_in_it_reaches_whoever_carries_it_out() {
        let mut dialog = SignInDialog::default();
        let course = asked(&mut dialog, 1, SignIn::default());
        course.tell(|sign_in| sign_in.is_shown(true));
        dialog.open_again();
        assert_eq!(wants(&course), Some(SignInWish::OpenAgain));
        dialog.hand_in();
        assert_eq!(wants(&course), None, "nothing was typed");
        let address = String::from("http://127.0.0.1:1/callback?code=c&state=s");
        dialog.type_address(address.clone());
        assert!(!format!("{dialog:?}").contains("code=c"));
        dialog.hand_in();
        assert_eq!(wants(&course), Some(SignInWish::HandIn(Redacted::new(address))));
    }
}
