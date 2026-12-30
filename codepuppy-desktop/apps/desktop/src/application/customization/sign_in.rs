//! The user's accounts with the services of connectors: from the press in a window over the lanes to the ledger, and back
//! to what the window shows. How a sign-in goes is decided in `codepuppy_extensions::sign_in`, and what comes of it or of
//! a sign-out in `codepuppy_extensions::connector_accounts`.

use codepuppy_extensions::connection::AuthorizationFailure;
use codepuppy_extensions::connector_accounts::AccountDone;
use codepuppy_extensions::sign_in::{ShownSignIn, SignInCourse, SignInTo};
use feature_customization::sign_in::SignInPress;

use super::*;
use crate::shell::SystemAsk;

impl CustomizationWindow {
    /// The sign-in the window asked for last, for as long as there is something to say of it.
    pub const fn sign_in(&self) -> Option<&ShownSignIn> {
        self.sign_in.shown()
    }
}

impl ExtensionsScope {
    /// Asks the user to sign in with the service of a connector and records what they connected, for the account that was
    /// signed in as they were asked.
    fn authorize_connector(&self, press: Press, to: SignInTo, course: SignInCourse) -> Job<Self> {
        let is_anew = course.now().is_anew();
        let ask = move |host: &mut ExtensionsHost, _: &dyn ClockPort| host.authorization(&to, is_anew);
        self.step(press, ask, move |own, pending, effects| {
            if let Some(page) = own.window(press.window) {
                page.sign_in.is_with(press.number, pending.of());
            }
            let sign_in = move || match pending.run(&course) {
                Err(gone @ AuthorizationFailure::Gone) => Err(gone.into()),
                done => Ok(done),
            };
            effects.go_on(press.outside(LaneName::ConnectorSignIn, sign_in, move |own, done, effects| match done {
                Ok(done) => own.goes_into_the_ledger(press, done, effects),
                Err(failure) => own.not_signed_in(press, failure),
            }));
            Step::GoesOn
        })
    }

    /// Signs the user out of a connector.
    pub(super) fn sign_out_connector(&self, press: Press, of: SignInTo) -> Job<Self> {
        let ask = move |host: &mut ExtensionsHost, _: &dyn ClockPort| host.sign_out(&of);
        self.step(press, ask, move |own, pending, effects| {
            let sign_out = move || {
                pending.run().map_err(|why| match why {
                    AuthorizationFailure::Gone => why.into(),
                    AuthorizationFailure::Cancelled | AuthorizationFailure::Failed(_) => {
                        CustomizationError::NotSignedOut
                    }
                })
            };
            effects.go_on(press.outside(own.outside_lane(LaneName::Cloud), sign_out, move |own, done, effects| {
                own.goes_into_the_ledger(press, done, effects)
            }));
            Step::GoesOn
        })
    }
}

impl Own<'_, ExtensionsScope> {
    /// What is `done` of an account for `press` is recorded.
    fn goes_into_the_ledger(&mut self, press: Press, done: AccountDone, effects: &mut Effects) -> Step {
        let is_up_to_the_engine = done.is_up_to_the_engine();
        let record =
            move |host: &mut ExtensionsHost, clock: &dyn ClockPort| match host.record_account(done, clock.now_utc()) {
                Err(CustomizationError::Authorization(failure)) => Ok(Some(failure)),
                recorded => recorded.map(|()| None),
            };
        effects.go_on(self.step(press, record, move |own, failure, _| {
            if is_up_to_the_engine {
                own.connectors_changed();
            }
            failure.map_or(Step::Ends(None), |failure| own.not_signed_in(press, failure))
        }));
        Step::GoesOn
    }

    /// The sign-in of `press` came to nothing, which its window says by itself.
    fn not_signed_in(&mut self, press: Press, failure: AuthorizationFailure) -> Step {
        if let Some(page) = self.window(press.window) {
            page.sign_in.fail(press.number, failure);
        }
        Step::Ends(None)
    }

    /// `window` typed `text` as the address the browser ended at.
    pub(in crate::application) fn type_sign_in_address(&mut self, window: WindowId, text: String) {
        if let Some(page) = self.window(window) {
            page.sign_in.type_address(text);
        }
    }

    /// Has the windows show how their sign-ins went on. Whether one shows something else now.
    pub(super) fn follow_sign_ins(&mut self) -> bool {
        self.windows().into_iter().fold(false, |has_changed, window| {
            let is_news = self.window(window).is_some_and(|page| page.sign_in.take_news());
            if is_news {
                self.redraw(window);
            }
            has_changed || is_news
        })
    }
}

impl HostCore {
    /// Has the user sign in with the service of a connector, and `window` show how it goes over its page.
    pub(super) fn begin_sign_in(&mut self, window: WindowId, to: SignInTo, sign_in: SignIn) -> Result<(), HostError> {
        let waker = self.kernel.waker.clone();
        let course = SignInCourse::new(sign_in, move || waker.wake());
        let press = self.press_in(window)?;
        let ask = self.extensions.authorize_connector(press, to.clone(), course.clone());
        self.begin_press(press, Awaited::SignIn, ask)?;
        if let Some(page) = self.own::<ExtensionsScope>().window(window) {
            page.sign_in.begin(press.number, to, course);
        }
        Ok(())
    }

    /// Takes a press in the sign-in `window` shows. One that is over by now needs nothing.
    pub(in crate::application) fn press_in_sign_in(
        &mut self,
        window: WindowId,
        press: SignInPress,
    ) -> Result<(), HostError> {
        let mut own = self.own::<ExtensionsScope>();
        let dialog = &mut own.window(window).ok_or(HostError::UnknownWindow)?.sign_in;
        match press {
            SignInPress::GiveUp => dialog.leave(),
            SignInPress::OpenAgain => dialog.open_again(),
            SignInPress::HandIn => dialog.hand_in(),
            SignInPress::Copy => {
                if let Some(diagnosis) = dialog.diagnosis() {
                    self.windows.ask_system(window, SystemAsk::CopyDiagnosis(diagnosis));
                }
            }
            SignInPress::Again | SignInPress::Anew => {
                if let Some((to, next)) = dialog.once_more(press == SignInPress::Anew) {
                    self.begin_sign_in(window, to, next)?;
                }
            }
        }
        self.windows.redraw(window);
        Ok(())
    }
}

impl DesktopHost {
    /// The clipboard took why the sign-in in `window` failed, or not.
    pub(crate) fn diagnosis_copied(&self, window: WindowId, is_copied: bool) {
        let mut core = self.core.borrow_mut();
        if !is_copied {
            core.windows.tell(window, HostError::OperationRefused(Message::AccountMenuNotCopied));
        }
        if let Some(page) = core.own::<ExtensionsScope>().window(window) {
            page.sign_in.copied(is_copied);
        }
        core.windows.redraw(window);
    }
}
