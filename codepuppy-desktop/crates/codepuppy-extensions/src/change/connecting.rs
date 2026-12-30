//! A connector that somebody has the engine start now and waits for: how often it is looked at meanwhile, how long that
//! is, and what counts as its answer. Whoever reaches the engine takes each step ([`StartSteps`]) and decides on none.

use std::time::Duration;

use codepuppy_contracts::ports::MonotonicInstant;

use super::{ListedConnector, SendOutcome};

/// How often a connector that is connecting is looked at.
const LOOKS_EVERY: Duration = Duration::from_millis(200);
/// How long the engine may take to connect one (`packages/core/src/mcp/client.ts`).
pub(crate) const CONNECTS_WITHIN: Duration = Duration::from_secs(30);

/// What is asked of the engine, and of whoever waits, while a connector starts.
pub trait StartSteps {
    /// The connector as the engine has it.
    type Found;
    /// Why the engine did not say how it has it.
    type Error;

    /// The connector as it is listed now. `None` where the engine does not have it, or its name is the user's by now: how
    /// theirs is says nothing about this one.
    fn find(&self) -> Result<Option<(ListedConnector, Self::Found)>, Self::Error>;

    /// Has the engine start `found`, which it answers once the start is over.
    fn start(&self, found: &Self::Found) -> SendOutcome;

    /// Has the engine end `found`, which nobody waits for any more.
    fn end(&self, found: &Self::Found);

    /// Whether something is still made for it: its container.
    fn is_made(&self) -> bool;

    /// Whether nobody waits for it any more.
    fn is_given_up(&self) -> bool;

    fn now(&self) -> MonotonicInstant;

    /// Lets `time` pass.
    fn pause(&self, time: Duration);
}

/// Has the engine start a connector now and waits until it answered or could not; says whether that switched it on.
/// While its container is made it is waited for: an image and a Docker that is opened take minutes. `None` when the
/// engine does not have it, when its name is the user's by now, or when nobody here saw how it ended. One with a service
/// to sign in with is the engine's from then on: switching it off would sign the user out.
pub fn start_and_wait<S: StartSteps>(by: &S) -> Result<Option<(S::Found, bool)>, S::Error> {
    let Some((listed, found)) = by.find()? else { return Ok(None) };
    let was_off = listed.is_free();
    // One that waits for its first use is listed as connected too, by what it offered when it last ran: that it
    // works now only shows once it was started, which is what the engine answers after, or once it was seen on the
    // way. A container takes longer than an answer is waited for.
    let mut is_started = listed == ListedConnector::Pending || by.start(&found) == SendOutcome::Ok;
    // An engine says itself when it gives one up that runs in a container.
    let mut waits_since = by.now();
    loop {
        if by.is_made() {
            waits_since = by.now();
        }
        let is_over = Duration::from_nanos(by.now().saturating_elapsed_since(waits_since)) >= CONNECTS_WITHIN;
        let Some((listed, found)) = by.find()? else { return Ok(None) };
        let is_connecting = listed == ListedConnector::Pending;
        is_started |= is_connecting;
        if !is_connecting || by.is_given_up() || is_over {
            let is_unseen = is_connecting || listed == ListedConnector::Connected && !is_started;
            if is_unseen && was_off {
                // Nobody waits for it any more.
                by.end(&found);
            }
            return Ok((!is_unseen).then_some((found, was_off)));
        }
        by.pause(LOOKS_EVERY);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::iter::{Peekable, once, repeat};

    use super::ListedConnector::{Connected, Disabled, Failed, NeedsSignIn, Pending};
    use super::*;

    const OFF: ListedConnector = Disabled { signs_in: false };

    type Lists = Box<dyn Iterator<Item = Option<ListedConnector>>>;

    /// An engine that lists the connector like this whenever it is looked at, in this order. It is given up once nothing
    /// is left of that.
    struct Engine {
        lists: RefCell<Peekable<Lists>>,
        answers: SendOutcome,
        /// For how long its container is made.
        made_for: Duration,
        passed: Cell<Duration>,
        starts: Cell<u32>,
        ends: Cell<u32>,
    }

    impl Engine {
        fn of(lists: impl IntoIterator<Item = Option<ListedConnector>> + 'static, answers: SendOutcome) -> Self {
            let lists: Lists = Box::new(lists.into_iter());
            let (made_for, passed) = (Duration::ZERO, Cell::default());
            let (starts, ends) = (Cell::default(), Cell::default());
            Self { lists: RefCell::new(lists.peekable()), answers, made_for, passed, starts, ends }
        }
    }

    impl StartSteps for Engine {
        type Found = ();
        type Error = &'static str;

        fn find(&self) -> Result<Option<(ListedConnector, ())>, &'static str> {
            let listed = self.lists.borrow_mut().next().ok_or("it was looked at once more")?;
            Ok(listed.map(|listed| (listed, ())))
        }

        fn start(&self, (): &()) -> SendOutcome {
            self.starts.set(self.starts.get() + 1);
            self.answers
        }

        fn end(&self, (): &()) {
            self.ends.set(self.ends.get() + 1);
        }

        fn is_made(&self) -> bool {
            self.passed.get() <= self.made_for
        }

        fn is_given_up(&self) -> bool {
            self.lists.borrow_mut().peek().is_none()
        }

        fn now(&self) -> MonotonicInstant {
            MonotonicInstant::from_nanos(u64::try_from(self.passed.get().as_nanos()).unwrap())
        }

        fn pause(&self, time: Duration) {
            self.passed.set(self.passed.get() + time);
        }
    }

    /// An image comes, and a Docker is opened first. Once its container runs, or could not be made, the engine says how
    /// it ended within the time of any other.
    #[test]
    fn a_connector_is_waited_for_as_long_as_its_container_is_made() {
        for (made_for, waited_for) in [(0, 30), (110, 140)] {
            let engine = Engine {
                made_for: Duration::from_secs(made_for),
                ..Engine::of(once(Some(OFF)).chain(repeat(Some(Pending))), SendOutcome::Ok)
            };
            assert_eq!(start_and_wait(&engine), Ok(None), "nobody saw how it ended");
            assert_eq!((engine.passed.get().as_secs(), engine.ends.get()), (waited_for, 1));
        }
    }

    /// Whoever tests a connector is told what was seen of this start and nothing else: one that is listed as connected may
    /// only wait for its first use. One that was off before is off again when nobody saw how it ended.
    #[test]
    fn a_start_counts_for_what_was_seen_of_it_and_one_that_nobody_waits_for_ends_as_it_was() {
        use SendOutcome::{Ok as Taken, Unconfirmed};
        let signed_in = Disabled { signs_in: true };
        for (what, lists, answers, starts, seen, ends) in [
            ("it is connected by the start", vec![Some(OFF), Some(Pending), Some(Connected)], Taken, 1, Some(true), 0),
            ("it was on before", vec![Some(Failed), Some(Connected)], Taken, 1, Some(false), 0),
            (
                "the user is signed in with its service",
                vec![Some(signed_in), Some(Connected)],
                Taken,
                1,
                Some(false),
                0,
            ),
            ("its service asks for a sign-in", vec![Some(OFF), Some(NeedsSignIn)], Taken, 1, Some(true), 0),
            ("it starts already", vec![Some(Pending), Some(Connected)], Unconfirmed, 0, Some(false), 0),
            ("nobody knows whether it was started", vec![Some(OFF), Some(Connected)], Unconfirmed, 1, None, 1),
            ("it was seen on the way", vec![Some(OFF), Some(Pending), Some(Connected)], Unconfirmed, 1, Some(true), 0),
            ("it is given up on the way", vec![Some(OFF), Some(Pending)], Taken, 1, None, 1),
            ("the same of one that was on", vec![Some(Failed), Some(Pending)], Taken, 1, None, 0),
            ("the engine does not have it", vec![None], Taken, 0, None, 0),
            ("its name is the user's by then", vec![Some(OFF), None], Taken, 1, None, 0),
        ] {
            let engine = Engine::of(lists, answers);
            let answer = start_and_wait(&engine).map(|found| found.map(|((), was_off)| was_off));
            assert_eq!((answer, engine.starts.get(), engine.ends.get()), (Ok(seen), starts, ends), "{what}");
        }
    }
}
