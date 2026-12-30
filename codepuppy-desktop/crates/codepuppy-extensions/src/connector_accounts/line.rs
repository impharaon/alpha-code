//! The order in which what the user asks of the sign-in of one connector is carried out (writer `mcp-governance`).
//!
//! One window may sign in to it, another change its account and a third sign out of it, and each of that takes its time:
//! a sign-in that was given up may be storing what the user finished as a sign-out begins. So each has a place from the
//! press on and is carried out once whatever was asked of the same connector before is. Nobody waits for another
//! connector, nor for the ledger, which hears of what was carried out in any order: there the last one counts.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use crate::sign_in::SignInTo;

#[derive(Clone, Debug, Default)]
pub struct SignInLine(Arc<Line>);

#[derive(Debug, Default)]
struct Line {
    places: Mutex<Places>,
    /// Somebody left.
    moved: Condvar,
}

#[derive(Debug, Default)]
struct Places {
    /// How many there were so far. Each has that as its number, so none is ever given twice.
    given: u64,
    /// Those somebody stands at, each with the connector it is of.
    taken: BTreeMap<u64, SignInTo>,
    /// The last one of each connector of which the ledger has what was carried out.
    booked: HashMap<SignInTo, u64>,
}

/// A place in it, which is left when this is dropped.
#[derive(Debug)]
pub struct Place {
    line: SignInLine,
    connector: SignInTo,
    number: u64,
}

/// What was carried out at a place, on its way to the ledger.
#[derive(Debug)]
pub struct CarriedOut {
    line: SignInLine,
    connector: SignInTo,
    number: u64,
}

impl SignInLine {
    /// The last place, for something the user just asked of the account with `connector`.
    pub fn stand(&self, connector: SignInTo) -> Place {
        let mut places = self.places();
        places.given += 1;
        let number = places.given;
        places.taken.insert(number, connector.clone());
        drop(places);
        Place { line: self.clone(), connector, number }
    }

    fn places(&self) -> MutexGuard<'_, Places> {
        self.0.places.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Place {
    /// Waits until everything that was asked of the same connector before is carried out, or came to nothing.
    pub fn wait(&self) {
        let is_behind =
            |places: &mut Places| places.taken.range(..self.number).any(|(_, before)| *before == self.connector);
        drop(self.line.0.moved.wait_while(self.line.places(), is_behind).unwrap_or_else(PoisonError::into_inner));
    }

    /// What was asked for is carried out: whoever waits goes on.
    pub fn carried_out(self) -> CarriedOut {
        CarriedOut { line: self.line.clone(), connector: self.connector.clone(), number: self.number }
    }
}

impl CarriedOut {
    /// Whether it goes into the ledger, which has it from then on. It is over where that has something already that was
    /// asked of the connector later.
    pub fn counts(self) -> bool {
        let Self { line, connector, number } = self;
        let mut places = line.places();
        let last = places.booked.entry(connector).or_default();
        let counts = *last < number;
        *last = number.max(*last);
        counts
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.line.places().taken.remove(&self.number);
        self.line.0.moved.notify_all();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
    use std::thread;
    use std::time::Duration;

    use codepuppy_contracts::entities::{InstallScope, PackageId, ProjectId};

    use super::*;
    use crate::key::PackageKey;

    const SOON: Duration = Duration::from_secs(20);

    fn connector(project: Option<&str>, entry: &str) -> SignInTo {
        let scope = project.map_or(InstallScope::Global, |project| InstallScope::Project {
            project_id: ProjectId::new(project).unwrap(),
        });
        SignInTo::Package(PackageKey { id: PackageId::new("acme:notes").unwrap(), scope }, Some(entry.to_owned()))
    }

    /// `place` says when its turn is, and is left after that once this was heard.
    fn waits(place: Place) -> Receiver<Place> {
        let (says, hears) = channel();
        thread::spawn(move || {
            place.wait();
            says.send(place).ok();
        });
        hears
    }

    fn is_waiting(hears: &Receiver<Place>) -> bool {
        matches!(hears.recv_timeout(Duration::from_millis(80)), Err(RecvTimeoutError::Timeout))
    }

    #[test]
    fn what_is_asked_of_one_connector_is_carried_out_in_that_order_and_holds_up_no_other() {
        let line = SignInLine::default();
        let first = line.stand(connector(None, "mcp:notes"));
        let [second, third, fourth] = [(); 3].map(|()| line.stand(connector(None, "mcp:notes")));
        let of_another = line.stand(connector(None, "mcp:board"));
        let of_a_project = line.stand(connector(Some("a"), "mcp:notes"));
        let of_the_users = line.stand(SignInTo::Written(String::from("mcp:notes")));

        first.wait();
        assert!(waits(of_another).recv_timeout(SOON).is_ok(), "that is another connector");
        for place in [of_a_project, of_the_users] {
            assert!(waits(place).recv_timeout(SOON).is_ok(), "and so is this one");
        }
        let [second, fourth] = [second, fourth].map(waits);
        // Whoever goes before it is their turn leaves nobody waiting for them, and lets nobody pass.
        drop(third);
        assert!(is_waiting(&second) && is_waiting(&fourth));
        drop(first);
        let second = second.recv_timeout(SOON).unwrap();
        assert!(is_waiting(&fourth), "the second is not done");
        let second = second.carried_out();
        let fourth = fourth.recv_timeout(SOON).expect("nobody waits for the ledger").carried_out();
        assert!(line.places().taken.is_empty());

        // The ledger hears of them the other way round.
        let of_another = line.stand(connector(None, "mcp:board")).carried_out();
        assert!(fourth.counts());
        assert!(!second.counts(), "that is over by now");
        assert!(of_another.counts(), "another connector has its own");
        assert!(line.stand(connector(None, "mcp:notes")).carried_out().counts(), "so has what is asked afterwards");
    }
}
