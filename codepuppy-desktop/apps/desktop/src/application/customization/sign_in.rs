//! The sign-in with the service of a connector as the window has it that asked for it, whichever page it shows: how it
//! goes, and what the user wants of it. What can come of one is decided in `codepuppy_extensions::sign_in`.

use codepuppy_extensions::connection::AuthorizationFailure;
use codepuppy_extensions::sign_in::{SignIn, SignInStage, SignInWish};
use feature_customization::sign_in::SignInPress;

use super::super::extensions_host::SignInCourse;
use super::*;
use crate::shell::SystemAsk;

/// The sign-in a window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownSignIn {
    /// The press it began with.
    press: u64,
    item: ItemRef,
    /// The connector of the package it is for, once that is known.
    part: Option<String>,
    course: SignInCourse,
    /// What the window typed of the address the browser ended at.
    typed: Redacted<String>,
    /// Why it failed is on the clipboard.
    is_copied: bool,
}

impl ShownSignIn {
    pub const fn item(&self) -> &ItemRef {
        &self.item
    }

    pub fn part(&self) -> Option<&str> {
        self.part.as_deref()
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

    fn has_failed(&self) -> bool {
        matches!(self.now().stage(), SignInStage::Failed(_))
    }
}

impl CustomizationWindow {
    /// The sign-in the window asked for last, for as long as there is something to say of it.
    pub const fn sign_in(&self) -> Option<&ShownSignIn> {
        self.sign_in.as_ref()
    }

    /// Gives up the sign-in the window shows, and shows it no longer.
    pub(super) fn leave_sign_in(&mut self) {
        if let Some(left) = self.sign_in.take() {
            left.course.ask(SignInWish::GiveUp);
        }
    }

    /// The press `number` is over. A sign-in that failed says so until the user leaves it.
    pub(super) fn end_sign_in(&mut self, number: u64) {
        self.sign_in.take_if(|shown| shown.press == number && !shown.has_failed());
    }
}

impl ExtensionsScope {
    /// Asks the user to sign in with the service of the connector `part`, or of the first that waits
    /// for it, and records what they connected, for the account that was signed in as they were asked.
    fn authorize_connector(
        &self,
        press: Press,
        key: PackageKey,
        part: Option<String>,
        course: SignInCourse,
    ) -> Job<Self> {
        let is_anew = course.now().is_anew();
        let ask =
            move |host: &mut ExtensionsHost, _: &dyn ClockPort| host.authorization(&key, part.as_deref(), is_anew);
        self.step(press, ask, move |own, pending, effects| {
            if let Some(shown) = own.shown_sign_in(press) {
                shown.part = Some(pending.entry_id().to_owned());
            }
            let sign_in = move || Ok(pending.run(&course));
            effects.go_on(press.outside(LaneName::ConnectorSignIn, sign_in, move |own, granted, effects| {
                let granted = match granted {
                    Ok(granted) => granted,
                    Err(failure) => return own.not_signed_in(press, failure),
                };
                let record = move |host: &mut ExtensionsHost, clock: &dyn ClockPort| match host
                    .record_authorization(granted, clock.now_utc())
                {
                    Err(CustomizationError::Authorization(failure)) => Ok(Some(failure)),
                    recorded => recorded.map(|()| None),
                };
                effects.go_on(own.step(press, record, move |own, failure, _| match failure {
                    Some(failure) => own.not_signed_in(press, failure),
                    None => Step::Ends(None),
                }));
                Step::GoesOn
            }));
            Step::GoesOn
        })
    }

    /// Signs the user out of the connector `part` of the package `key`.
    pub(super) fn sign_out_connector(&self, press: Press, key: PackageKey, part: String) -> Job<Self> {
        let ask = move |host: &mut ExtensionsHost, _: &dyn ClockPort| host.sign_out(&key, &part);
        self.step(press, ask, move |own, pending, effects| {
            let lane = own.outside_lane(LaneName::Cloud);
            effects.go_on(press.outside(
                lane,
                move || pending.run(),
                move |own, out, effects| {
                    let record = move |host: &mut ExtensionsHost, clock: &dyn ClockPort| {
                        host.record_sign_out(out, clock.now_utc())
                    };
                    effects.go_on(own.step(press, record, |_, (), _| Step::Ends(None)));
                    Step::GoesOn
                },
            ));
            Step::GoesOn
        })
    }
}

impl Own<'_, ExtensionsScope> {
    /// The sign-in of `press`, if its window still shows that.
    fn shown_sign_in(&mut self, press: Press) -> Option<&mut ShownSignIn> {
        self.window(press.window)?.sign_in.as_mut().filter(|shown| shown.press == press.number)
    }

    /// The sign-in of `press` came to nothing. Its window says why, unless it was given up.
    fn not_signed_in(&mut self, press: Press, failure: AuthorizationFailure) -> Step {
        if let AuthorizationFailure::Failed(failure) = failure
            && let Some(shown) = self.shown_sign_in(press)
        {
            shown.course.tell(|sign_in| sign_in.fails(failure));
        }
        Step::Ends(None)
    }

    /// `window` typed `text` as the address the browser ended at.
    pub(in crate::application) fn type_sign_in_address(&mut self, window: WindowId, text: String) {
        if let Some(shown) = self.window(window).and_then(|page| page.sign_in.as_mut()) {
            shown.typed = Redacted::new(text);
        }
    }
}

impl HostCore {
    /// Has the user sign in with the service of the connector `part` of `item`, or of the first that waits for that, and
    /// `window` show how it goes over its page. One it shows already is given up.
    pub(super) fn begin_sign_in(
        &mut self,
        window: WindowId,
        item: ItemRef,
        part: Option<String>,
        sign_in: SignIn,
    ) -> Result<(), HostError> {
        let course = SignInCourse::new(sign_in, self.kernel.waker.clone());
        let press = self.press_in(window)?;
        let key = PackageKey { id: item.id.clone(), scope: item.scope.clone() };
        let ask = self.extensions.authorize_connector(press, key, part.clone(), course.clone());
        self.begin_press(press, Awaited::SignIn, ask)?;
        if let Some(page) = self.own::<ExtensionsScope>().window(window) {
            page.leave_sign_in();
            let typed = Redacted::new(String::new());
            page.sign_in = Some(ShownSignIn { press: press.number, item, part, course, typed, is_copied: false });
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
        let page = own.window(window).ok_or(HostError::UnknownWindow)?;
        let Some(shown) = &page.sign_in else { return Ok(()) };
        let now = shown.now();
        match (press, now.stage()) {
            (SignInPress::GiveUp, _) => page.leave_sign_in(),
            (SignInPress::OpenAgain, _) => drop(shown.course.ask(SignInWish::OpenAgain)),
            (SignInPress::HandIn, _) => drop(shown.course.ask(SignInWish::HandIn(shown.typed.clone()))),
            (SignInPress::Copy, SignInStage::Failed(failure)) => {
                self.windows.ask_system(window, SystemAsk::CopyDiagnosis(failure.diagnosis()));
            }
            (SignInPress::Again | SignInPress::Anew, SignInStage::Failed(_)) => {
                let (item, part) = (shown.item.clone(), shown.part.clone());
                let sign_in = if press == SignInPress::Anew { SignIn::anew() } else { now.again() };
                self.begin_sign_in(window, item, part, sign_in)?;
            }
            (SignInPress::Copy | SignInPress::Again | SignInPress::Anew, _) => {}
        }
        self.windows.redraw(window);
        Ok(())
    }

    /// Has the windows show how the sign-ins went on. Whether one shows something else now.
    pub(super) fn follow_sign_ins(&mut self) -> bool {
        let mut has_changed = false;
        for window in self.windows.ids() {
            let mut own = self.own::<ExtensionsScope>();
            let shown = own.window(window).and_then(|page| page.sign_in.as_ref());
            if shown.is_some_and(|shown| shown.course.take_news()) {
                self.windows.redraw(window);
                has_changed = true;
            }
        }
        has_changed
    }
}

impl DesktopHost {
    /// The clipboard took why the sign-in in `window` failed, or not.
    pub(crate) fn diagnosis_copied(&self, window: WindowId, is_copied: bool) {
        let mut core = self.core.borrow_mut();
        if !is_copied {
            core.windows.tell(window, HostError::OperationRefused(Message::AccountMenuNotCopied));
        }
        if let Some(shown) = core.own::<ExtensionsScope>().window(window).and_then(|page| page.sign_in.as_mut()) {
            shown.is_copied = is_copied;
        }
        core.windows.redraw(window);
    }
}
