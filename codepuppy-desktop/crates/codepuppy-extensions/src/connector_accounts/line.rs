//! The order in which what the user asks of the sign-in of one connector is carried out (writer `mcp-governance`).
//!
//! One window may sign in to it, another change its account and a third sign out of it, and each of that takes its time:
//! a sign-in that was given up may be storing what the user finished as a sign-out begins. So each has a place from the
//! press on and is carried out once whatever was asked of the same connector before is. Nobody waits for the ledger,
//! which hears of what was carried out in any order: there the last one counts.
//!
//! Nobody waits for another connector either, but for one: the engine knows a connector by its name alone, and at the end
//! of a sign-out it ends what it keeps under that. So whoever has the name by then is signed in once that is over.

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
    /// Those somebody stands at, each with what they stand there for.
    taken: BTreeMap<u64, Asked>,
    /// The last one of each connector of which the ledger has what was carried out.
    booked: HashMap<SignInTo, u64>,
}

/// What is asked of the account with a connector.
#[derive(Clone, Debug)]
pub struct Asked {
    pub connector: SignInTo,
    /// What the engine calls it.
    pub name: String,
    /// The user wants out.
    pub is_out: bool,
}

impl Asked {
    /// Whether what is asked `later` is carried out only after this.
    fn holds_up(&self, later: &Self) -> bool {
        self.connector == later.connector || self.is_out && self.name == later.name
    }
}

/// A place in it, which is left when this is dropped.
#[derive(Debug)]
pub struct Place {
    line: SignInLine,
    asked: Asked,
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
    /// The last place, for what the user just `asked`.
    pub fn stand(&self, asked: Asked) -> Place {
        let mut places = self.places();
        places.given += 1;
        let number = places.given;
        places.taken.insert(number, asked.clone());
        drop(places);
        Place { line: self.clone(), asked, number }
    }

    fn places(&self) -> MutexGuard<'_, Places> {
        self.0.places.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Place {
    /// Waits until everything that was asked of the same connector before is carried out, or came to nothing, and every
    /// sign-out of one that had its name.
    pub fn wait(&self) {
        let is_behind =
            |places: &mut Places| places.taken.range(..self.number).any(|(_, before)| before.holds_up(&self.asked));
        drop(self.line.0.moved.wait_while(self.line.places(), is_behind).unwrap_or_else(PoisonError::into_inner));
    }

    /// What was asked for is carried out: whoever waits goes on.
    pub fn carried_out(self) -> CarriedOut {
        CarriedOut { line: self.line.clone(), connector: self.asked.connector.clone(), number: self.number }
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

    fn to_sign_in(connector: SignInTo) -> Asked {
        Asked { name: format!("{connector:?}"), connector, is_out: false }
    }

    fn connector(project: Option<&str>, entry: &str) -> Asked {
        let scope = project.map_or(InstallScope::Global, |project| InstallScope::Project {
            project_id: ProjectId::new(project).unwrap(),
        });
        let package = PackageKey { id: PackageId::new("acme:notes").unwrap(), scope };
        to_sign_in(SignInTo::Package(package, Some(entry.to_owned())))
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
        let of_the_users = line.stand(to_sign_in(SignInTo::Written(String::from("mcp:notes"))));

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

    /// The user removes a package while the engine still signs out of its connector, and signs in to that of another one,
    /// which has the name by now. The engine would end that sign-in as well as it comes to the end of the sign-out.
    #[test]
    fn who_has_the_name_of_a_connector_that_is_signed_out_of_waits_until_that_is_over() {
        let line = SignInLine::default();
        let docs = |package: &str, is_out| {
            let package = PackageKey { id: PackageId::new(package).unwrap(), scope: InstallScope::Global };
            Asked { name: String::from("docs"), is_out, ..to_sign_in(SignInTo::Package(package, None)) }
        };
        let signs_in = line.stand(docs("acme:old", false));
        let next = waits(line.stand(docs("acme:new", false)));
        assert!(next.recv_timeout(SOON).is_ok(), "a sign-in that waits for the user ends nothing of another");
        drop(signs_in);

        let signs_out = line.stand(docs("acme:old", true));
        let next = waits(line.stand(docs("acme:new", false)));
        let of_another = waits(line.stand(connector(None, "mcp:board")));
        assert!(of_another.recv_timeout(SOON).is_ok());
        assert!(is_waiting(&next), "it would be signed out again");
        drop(signs_out);
        assert!(next.recv_timeout(SOON).is_ok());
    }
}
