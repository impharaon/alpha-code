//! How a sign-in is carried out once it was asked for: what follows what, how long the user and the engine have for it,
//! and what ends it. Whoever reaches the engine and the browser takes each step ([`SignInSteps`]) and decides on none.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use codepuppy_contracts::ports::MonotonicInstant;

use super::{AddressRefusal, SignInCourse, SignInFailure, SignInFault, SignInWish};
use crate::change::{CONNECTS_WITHIN, ListedConnector};
use crate::connection::AuthorizationFailure;
use crate::connector_failure::ConnectorFailure;

/// How often the engine is asked how far a sign-in is, as V1 does.
const LOOKS_EVERY: Duration = Duration::from_secs(1);
/// The engine lets an attempt expire well before this.
const USER_WITHIN: Duration = Duration::from_secs(15 * 60);

/// How far the engine is with a sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInProgress {
    Pending,
    Complete,
    /// It came to nothing, in the words of the engine.
    Failed(String),
    /// Nobody finished it in time.
    Expired,
}

/// What a sign-in that began asks of the engine and the browser.
pub trait SignInSteps {
    /// Whether its page takes the address the browser ended at. An error where there is no page to show.
    fn takes_address(&self) -> Result<bool, SignInFault>;

    /// Shows its page in the browser.
    fn open(&self) -> Result<(), SignInFault>;

    /// Hands in the `address` the browser ended at. Why it was not taken, if it was not.
    fn hand_in(&self, address: &str) -> Option<AddressRefusal>;

    fn progress(&self) -> Result<SignInProgress, AuthorizationFailure>;

    /// Gives it up. Whether the user had finished it by then, which the engine keeps.
    fn give_up(&self) -> bool;

    /// Whether the service confirmed that it took back what this one took the place of.
    fn is_taken_back(&self) -> bool;

    /// How the connector is by now, and what the engine says of that. `None` where nobody can tell.
    fn connector(&self) -> Option<(ListedConnector, Option<String>)>;

    fn now(&self) -> MonotonicInstant;
}

/// The sign-ins the user asks for, by the turn of each. Only the last one goes on: a page the user closed holds nothing up.
#[derive(Debug, Default)]
pub struct SignInTurns(AtomicU64);

impl SignInTurns {
    /// The turn of a sign-in the user just asked for.
    pub fn take(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn is_last(&self, turn: u64) -> bool {
        self.0.load(Ordering::SeqCst) == turn
    }

    /// [`AuthorizationFailure::Cancelled`] for the sign-in of a `turn` that is over: it does not even begin.
    pub fn still(&self, turn: u64) -> Result<(), AuthorizationFailure> {
        if self.is_last(turn) { Ok(()) } else { Err(AuthorizationFailure::Cancelled) }
    }

    /// Carries out the sign-in of `turn`, which began: shows its page, waits for the user and does meanwhile what they
    /// want of it in `course`, then waits until the connector has it. Returns whether the service confirmed that it took
    /// back what they were signed in with before.
    pub fn carry_out(
        &self,
        turn: u64,
        course: &SignInCourse,
        by: &dyn SignInSteps,
    ) -> Result<bool, AuthorizationFailure> {
        Carried { turns: self, turn, course, by, looks_every: LOOKS_EVERY }.out()
    }
}

/// A sign-in while it goes on.
struct Carried<'a> {
    turns: &'a SignInTurns,
    turn: u64,
    course: &'a SignInCourse,
    by: &'a dyn SignInSteps,
    looks_every: Duration,
}

impl Carried<'_> {
    fn out(&self) -> Result<bool, AuthorizationFailure> {
        // It may have ended by itself, and the engine lets one expire that this cannot reach. What the user had
        // finished by then the engine keeps, and so it counts.
        self.wait_for_user().or_else(|why| if self.by.give_up() { Ok(()) } else { Err(why) })?;
        let is_confirmed = self.by.is_taken_back();
        self.takes_effect()?;
        Ok(is_confirmed)
    }

    fn is_last(&self) -> bool {
        self.turns.is_last(self.turn)
    }

    fn is_within(&self, time: Duration, since: MonotonicInstant) -> bool {
        Duration::from_nanos(self.by.now().saturating_elapsed_since(since)) < time
    }

    /// Shows the page and waits for the user, and does meanwhile what they want of it in the course.
    fn wait_for_user(&self) -> Result<(), AuthorizationFailure> {
        let Self { course, by, .. } = self;
        let takes_address = by.takes_address()?;
        // They may have given it up while its service was asked for the page.
        if !self.is_last() || course.wait(Duration::ZERO) == Some(SignInWish::GiveUp) {
            return Err(AuthorizationFailure::Cancelled);
        }
        by.open()?;
        course.tell(|it| it.is_shown(takes_address));
        let since = by.now();
        while self.is_last() {
            if !self.is_within(USER_WITHIN, since) {
                return Err(SignInFault::Expired.into());
            }
            match course.wait(self.looks_every) {
                Some(SignInWish::GiveUp) => break,
                Some(SignInWish::OpenAgain) => by.open()?,
                Some(SignInWish::HandIn(address)) => {
                    if let Some(why) = by.hand_in(address.expose_secret().trim()) {
                        course.tell(|it| it.refuses(why));
                    }
                }
                None => {}
            }
            match by.progress()? {
                SignInProgress::Pending => {}
                SignInProgress::Complete => return Ok(()),
                SignInProgress::Failed(words) => return Err(AuthorizationFailure::in_words(&words)),
                SignInProgress::Expired => return Err(SignInFault::Expired.into()),
            }
        }
        Err(AuthorizationFailure::Cancelled)
    }

    /// Waits until the engine has connected the connector with what the user signed in to, and fails if its service asks
    /// for a sign-in as before. That a connector does not run for another reason says nothing about the sign-in. Nobody
    /// waits for that any more once they gave it up.
    fn takes_effect(&self) -> Result<(), AuthorizationFailure> {
        let since = self.by.now();
        let mut asked_before = false;
        while self.is_within(CONNECTS_WITHIN, since) && self.is_last() {
            // The engine begins to connect it a moment after that.
            if self.course.wait(self.looks_every) == Some(SignInWish::GiveUp) {
                break;
            }
            let Some((now, said)) = self.by.connector() else { break };
            match now {
                ListedConnector::Pending => asked_before = false,
                ListedConnector::NeedsSignIn if asked_before => {
                    let (_, said) = ConnectorFailure::split(said.as_deref().unwrap_or_default());
                    return Err(SignInFailure::saying(SignInFault::StillWanted, said).into());
                }
                ListedConnector::NeedsSignIn => asked_before = true,
                ListedConnector::Absent
                | ListedConnector::Disabled { .. }
                | ListedConnector::Connected
                | ListedConnector::Failed => break,
            }
        }
        Ok(())
    }
}

impl AuthorizationFailure {
    /// How a sign-in ended that the engine says this of.
    pub fn in_words(words: &str) -> Self {
        SignInFailure::in_words(words).map_or(Self::Cancelled, Self::Failed)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::iter::{empty, once};
    use std::rc::Rc;

    use codepuppy_contracts::primitives::Redacted;

    use super::SignInProgress::{Complete, Expired, Failed, Pending};
    use super::*;

    /// What happens while the engine is asked how far a sign-in is, and what it says then.
    type Look = (Option<Box<dyn Fn()>>, SignInProgress);

    /// An engine and a browser that do as they are told, and what they were asked. A second passes with each look.
    struct Steps {
        looks: RefCell<Box<dyn Iterator<Item = Look>>>,
        /// How the connector is, each time it is looked at.
        is: RefCell<Box<dyn Iterator<Item = ListedConnector>>>,
        /// The user has finished it by the time it is given up.
        is_finished: bool,
        has_no_browser: bool,
        passed: Cell<u64>,
        opened: Cell<u32>,
        handed_in: RefCell<Vec<String>>,
        given_up: Cell<u32>,
    }

    impl Steps {
        fn of(looks: impl IntoIterator<Item = Look> + 'static) -> Self {
            Self {
                looks: RefCell::new(Box::new(looks.into_iter())),
                is: RefCell::new(Box::new(once(ListedConnector::Connected))),
                is_finished: false,
                has_no_browser: false,
                passed: Cell::default(),
                opened: Cell::default(),
                handed_in: RefCell::default(),
                given_up: Cell::default(),
            }
        }

        fn a_second_passes(&self) {
            self.passed.set(self.passed.get() + 1);
        }

        fn carry_out(
            &self,
            turns: &SignInTurns,
            turn: u64,
            course: &SignInCourse,
        ) -> Result<bool, AuthorizationFailure> {
            Carried { turns, turn, course, by: self, looks_every: Duration::ZERO }.out()
        }
    }

    impl SignInSteps for Steps {
        fn takes_address(&self) -> Result<bool, SignInFault> {
            Ok(true)
        }

        fn open(&self) -> Result<(), SignInFault> {
            self.opened.set(self.opened.get() + 1);
            if self.has_no_browser { Err(SignInFault::NoBrowser) } else { Ok(()) }
        }

        fn hand_in(&self, address: &str) -> Option<AddressRefusal> {
            self.handed_in.borrow_mut().push(address.to_owned());
            (address == "of another").then_some(AddressRefusal::OfAnother)
        }

        fn progress(&self) -> Result<SignInProgress, AuthorizationFailure> {
            self.a_second_passes();
            let (happens, says) = self.looks.borrow_mut().next().expect("it was looked at once more");
            happens.iter().for_each(|happens| happens());
            Ok(says)
        }

        fn give_up(&self) -> bool {
            self.given_up.set(self.given_up.get() + 1);
            self.is_finished
        }

        fn is_taken_back(&self) -> bool {
            true
        }

        fn connector(&self) -> Option<(ListedConnector, Option<String>)> {
            self.a_second_passes();
            let now = self.is.borrow_mut().next()?;
            Some((now, Some(String::from("[codepuppy:needs_auth] sign in"))))
        }

        fn now(&self) -> MonotonicInstant {
            MonotonicInstant::from_nanos(self.passed.get() * 1_000_000_000)
        }
    }

    #[test]
    fn what_the_user_wants_of_a_page_is_done_until_the_engine_says_how_it_ended() {
        let (turns, course) = (SignInTurns::default(), SignInCourse::default());
        let turn = turns.take();
        let asks = |wish: SignInWish| -> Look {
            let course = course.clone();
            (Some(Box::new(move || assert!(course.ask(wish.clone())))), Pending)
        };
        let address = |text: &str| SignInWish::HandIn(Redacted::new(text.to_owned()));
        let refused = course.clone();
        let is_refused = move || assert_eq!(refused.now().refused(), Some(AddressRefusal::OfAnother));
        let steps = Steps::of([
            asks(SignInWish::OpenAgain),
            asks(address(" of another ")),
            (Some(Box::new(is_refused)), Pending),
            asks(address("of this one")),
            (None, Complete),
        ]);
        assert_eq!(steps.carry_out(&turns, turn, &course), Ok(true));
        assert_eq!((steps.opened.get(), steps.given_up.get()), (2, 0));
        assert_eq!(*steps.handed_in.borrow(), ["of another", "of this one"]);
    }

    /// Whatever ends it here ends it in the engine as well. What the user had finished by then counts all the same.
    #[test]
    fn a_sign_in_that_ends_here_is_given_up_and_counts_only_if_the_user_had_finished_it() {
        let said = |words: &str| Failed(words.to_owned());
        let nothing: fn(&SignInTurns, &SignInCourse) = |_, _| ();
        let is_over: fn(&SignInTurns, &SignInCourse) = |turns, _| _ = turns.take();
        let gives_up: fn(&SignInTurns, &SignInCourse) = |_, course| assert!(course.ask(SignInWish::GiveUp));
        let cancelled = AuthorizationFailure::Cancelled;
        let (denied, expired) = (SignInFailure::saying(SignInFault::Denied, "no"), SignInFault::Expired);
        for (what, before, says, has_no_browser, opened, after, failure) in [
            ("another one was asked for", is_over, vec![], false, 0, 0, cancelled.clone()),
            ("the user gave it up", gives_up, vec![], false, 0, 0, cancelled.clone()),
            ("the engine says that", nothing, vec![Pending, said("[codepuppy:cancelled] ")], false, 1, 2, cancelled),
            ("nobody finishes it", nothing, vec![Pending; 900], false, 1, 900, expired.into()),
            ("the engine says so", nothing, vec![Expired], false, 1, 1, expired.into()),
            ("no browser shows its page", nothing, vec![], true, 1, 0, SignInFault::NoBrowser.into()),
            ("its service refuses", nothing, vec![said("[codepuppy:access_denied] no")], false, 1, 1, denied.into()),
        ] {
            for is_finished in [false, true] {
                let (turns, course) = (SignInTurns::default(), SignInCourse::default());
                let turn = turns.take();
                before(&turns, &course);
                let looks = says.clone().into_iter().map(|says| -> Look { (None, says) });
                let is = RefCell::new(Box::new(empty()) as Box<dyn Iterator<Item = _>>);
                let steps = Steps { is, is_finished, has_no_browser, ..Steps::of(looks) };
                let ended = steps.carry_out(&turns, turn, &course);
                let expected = if is_finished { Ok(true) } else { Err(failure.clone()) };
                assert_eq!(ended, expected, "{what}, {is_finished}");
                assert_eq!((steps.opened.get(), steps.given_up.get()), (opened, 1), "{what}, {is_finished}");
                assert!(is_finished || steps.passed.get() == after, "{what}: {} seconds", steps.passed.get());
            }
        }
    }

    /// While the engine is asked about this one.
    #[test]
    fn a_sign_in_ends_once_the_user_gives_it_up_or_asks_for_another() {
        for is_another in [true, false] {
            let (turns, course) = (Rc::new(SignInTurns::default()), SignInCourse::default());
            let (turn, later, of_the_user) = (turns.take(), Rc::clone(&turns), course.clone());
            let happens = move || {
                if is_another {
                    later.take();
                } else {
                    assert!(of_the_user.ask(SignInWish::GiveUp));
                }
            };
            let steps = Steps::of([(Some(Box::new(happens) as Box<dyn Fn()>), Pending)]);
            let ended = steps.carry_out(&turns, turn, &course);
            assert_eq!(ended, Err(AuthorizationFailure::Cancelled), "{is_another}");
            assert_eq!((steps.opened.get(), steps.given_up.get()), (1, 1), "{is_another}");
            assert_eq!(turns.still(turn).is_err(), is_another);
        }
    }

    /// The engine begins to connect a moment after the sign-in is complete, so the first time the service asks for one says
    /// nothing yet.
    #[test]
    fn a_sign_in_came_to_nothing_only_when_the_service_asks_for_it_twice() {
        use ListedConnector::{Connected, Failed, NeedsSignIn, Pending};
        for (is, still_wanted, waited_for) in [
            (vec![NeedsSignIn, NeedsSignIn], true, 2),
            (vec![NeedsSignIn, Pending, NeedsSignIn, Connected], false, 4),
            (vec![NeedsSignIn, Connected], false, 2),
            (vec![Pending, Failed], false, 2),
            // Nobody can tell, and so nothing is said against it.
            (vec![], false, 1),
            // It takes too long.
            (vec![Pending; 30], false, 30),
        ] {
            let turns = SignInTurns::default();
            let is = RefCell::new(Box::new(is.into_iter()) as Box<dyn Iterator<Item = _>>);
            let steps = Steps { is, ..Steps::of([(None, Complete)]) };
            let ended = steps.carry_out(&turns, turns.take(), &SignInCourse::default());
            let failure = SignInFailure::saying(SignInFault::StillWanted, "sign in");
            assert_eq!(ended, if still_wanted { Err(failure.into()) } else { Ok(true) });
            assert_eq!((steps.passed.get(), steps.given_up.get()), (1 + waited_for, 0), "the user finished it");
        }
    }
}
