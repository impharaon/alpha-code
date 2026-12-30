//! How an engine that runs comes to have one connector in one of its folders: in which order it is looked at, told and
//! looked at again. Whoever reaches the engine takes each step ([`ConnectorSteps`]) and decides on none of them; what an
//! answer leads to [`ConnectorRegistrations`] says.

use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{
    AfterPut, ConnectorPlace, ConnectorRegistrations, ConnectorSpec, EnableAction, EnableReason, FollowUp,
    ListedConnector, PutNext, SendOutcome,
};

/// How a connector is to be in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WantedConnector {
    As(ConnectorSpec),
    /// It is a process, and something it is started with is not there. One that was started with it before goes.
    Incomplete,
    /// An engine is told nothing of one like this.
    Untold,
}

/// What an engine says of one connector in one folder, and what it is told of it.
pub trait ConnectorSteps {
    /// Why there is no answer.
    type Error;

    /// How the engine has it now. The steps that follow are about what was found then.
    fn look(&mut self) -> Result<ListedConnector, Self::Error>;

    /// Whether the engine has only said nothing yet, and is asked again later.
    fn is_silence(error: &Self::Error) -> bool;

    /// How it is to be there, by what it is started from now.
    fn wanted(&mut self) -> WantedConnector;

    /// Whether the engine still has a folder open that the user took back.
    fn has_what_was_taken_back(&mut self) -> bool;

    /// Ends what was found, and has the engine forget what that was added with.
    fn take_off(&mut self) -> Result<(), Self::Error>;

    /// Tells the engine of it as it is wanted (`PUT`).
    fn put(&mut self) -> SendOutcome;

    /// Has the engine start what was found (`POST /connect`).
    fn connect(&mut self) -> SendOutcome;
}

/// Held only between the steps: whoever gives a name away never waits for an engine.
fn lock(known: &Mutex<ConnectorRegistrations>) -> MutexGuard<'_, ConnectorRegistrations> {
    known.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ConnectorRegistrations {
    /// Has an engine have the connector at `place` as it is wanted. It is looked at first, and then
    /// [said](Self::decide_enable) whether it is registered already, needs taking off before it is told anew, is told or
    /// started once, or stayed unclear.
    pub fn enable<E: ConnectorSteps>(
        known: &Mutex<Self>,
        place: &ConnectorPlace,
        reason: EnableReason,
        engine: &mut E,
    ) -> Result<FollowUp, E::Error> {
        let listed = engine.look()?;
        let spec = match engine.wanted() {
            WantedConnector::As(spec) => spec,
            WantedConnector::Incomplete => {
                if lock(known).is_local_held(place) {
                    take_off(listed, engine)?;
                    lock(known).remove(place);
                }
                return Ok(FollowUp::Done);
            }
            WantedConnector::Untold => return Ok(FollowUp::Done),
        };
        let action = lock(known).decide_enable(place, &spec, listed, reason);
        let clean_before = match action {
            EnableAction::Done => return Ok(FollowUp::Done),
            EnableAction::Unclear => return Ok(FollowUp::Unclear),
            EnableAction::Connect => {
                let sent = engine.connect();
                return Ok(lock(known).record_connect(place, sent));
            }
            EnableAction::Put { clean_before } => clean_before,
            EnableAction::TakeOffAndPut => {
                take_off(listed, engine)?;
                match engine.look() {
                    Ok(ListedConnector::Absent) => {
                        lock(known).remove(place);
                        true
                    }
                    Ok(_) => {
                        lock(known).record_unclear(place.clone(), spec);
                        return Ok(FollowUp::Unclear);
                    }
                    Err(error) if E::is_silence(&error) => return Ok(FollowUp::AskAgain),
                    Err(error) => return Err(error),
                }
            }
        };
        let is_left = lock(known).is_left(&place.name);
        let sent = if is_left || !spec.is_remote && engine.has_what_was_taken_back() {
            // The user is being signed out of what had the name before, and would be of this one with it. Or this one could
            // still write there, as a process: the engine that follows is told of it.
            SendOutcome::NotSent
        } else {
            engine.put()
        };
        let next = lock(known).record_put(place.clone(), spec, sent, clean_before);
        match next {
            PutNext::Done => Ok(FollowUp::Done),
            PutNext::Unclear => Ok(FollowUp::Unclear),
            PutNext::AskAgain => Ok(FollowUp::AskAgain),
            PutNext::ReadAfterPut => {
                let read = match engine.look() {
                    Ok(listed) => Some(listed),
                    Err(error) if E::is_silence(&error) => None,
                    Err(error) => return Err(error),
                };
                let after = lock(known).record_after_put(place, read);
                Ok(match after {
                    AfterPut::Done => FollowUp::Done,
                    AfterPut::AskAgain => FollowUp::AskAgain,
                    AfterPut::Connect => {
                        let sent = engine.connect();
                        lock(known).record_connect(place, sent)
                    }
                })
            }
        }
    }
}

/// Has `engine` end what it has, which it `listed`, if that is anything.
fn take_off<E: ConnectorSteps>(listed: ListedConnector, engine: &mut E) -> Result<(), E::Error> {
    if listed == ListedConnector::Absent { Ok(()) } else { engine.take_off() }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::VecDeque;

    use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration};
    use codepuppy_contracts::primitives::Sha256Digest;

    use super::*;

    /// Why the engine of a test does not say how it has the connector.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Unsaid {
        Silence,
        Refusal,
    }

    /// An engine that says this whenever it is looked at, in this order, and what was done with it.
    struct Engine<'a> {
        known: &'a Mutex<ConnectorRegistrations>,
        says: VecDeque<Result<ListedConnector, Unsaid>>,
        wanted: WantedConnector,
        has_what_was_taken_back: bool,
        put: SendOutcome,
        connect: SendOutcome,
        done: Vec<&'static str>,
    }

    impl Engine<'_> {
        fn does(&mut self, step: &'static str) {
            assert!(self.known.try_lock().is_ok(), "{step}: somebody who gives a name away waits for the engine");
            self.done.push(step);
        }
    }

    impl ConnectorSteps for Engine<'_> {
        type Error = Unsaid;

        fn look(&mut self) -> Result<ListedConnector, Unsaid> {
            self.does("look");
            self.says.pop_front().unwrap_or(Err(Unsaid::Refusal))
        }

        fn is_silence(error: &Unsaid) -> bool {
            *error == Unsaid::Silence
        }

        fn wanted(&mut self) -> WantedConnector {
            self.wanted.clone()
        }

        fn has_what_was_taken_back(&mut self) -> bool {
            self.has_what_was_taken_back
        }

        fn take_off(&mut self) -> Result<(), Unsaid> {
            self.does("take off");
            Ok(())
        }

        fn put(&mut self) -> SendOutcome {
            self.does("put");
            self.put
        }

        fn connect(&mut self) -> SendOutcome {
            self.does("connect");
            self.connect
        }
    }

    fn place() -> ConnectorPlace {
        let folder = CanonicalDirectory::new("/work/site").unwrap();
        ConnectorPlace { generation: EngineGeneration::new(1), name: String::from("notes"), folder }
    }

    fn spec(config: &str) -> ConnectorSpec {
        ConnectorSpec {
            project: None,
            setup: None,
            config: Sha256Digest::hash_bytes(config.as_bytes()),
            is_remote: false,
        }
    }

    /// An engine that is told to sign out ends whatever has the name when it gets there. Red before: who came next was told
    /// of at once, and went with the one before.
    #[test]
    fn who_has_a_name_next_is_registered_once_the_one_before_is_signed_out() {
        let known = Mutex::new(ConnectorRegistrations::default());
        let turn = |says: Vec<Result<ListedConnector, Unsaid>>| {
            let mut engine = Engine {
                known: &known,
                says: says.into(),
                wanted: WantedConnector::As(spec("1")),
                has_what_was_taken_back: false,
                put: SendOutcome::Ok,
                connect: SendOutcome::Ok,
                done: Vec::new(),
            };
            let followed = ConnectorRegistrations::enable(&known, &place(), EnableReason::Automatic, &mut engine);
            (engine.done, followed)
        };
        lock(&known).tells("notes");
        lock(&known).leaves("notes");
        assert_eq!(turn(vec![Ok(ListedConnector::Absent)]), (vec!["look"], Ok(FollowUp::AskAgain)));
        assert!(!lock(&known).answered("notes"), "nobody else waits to hear of it");
        let says = vec![Ok(ListedConnector::Absent), Ok(ListedConnector::Connected)];
        assert_eq!(turn(says), (vec!["look", "put", "look"], Ok(FollowUp::Done)));
    }

    /// The whole of what an engine is asked of one connector, one time after another. It is told nothing twice of which it
    /// may have taken the first, and nothing beside what it runs still under that name.
    #[test]
    fn an_engine_is_looked_at_before_it_is_told_of_a_connector_and_told_nothing_twice() {
        use FollowUp::{AskAgain, Done, Unclear};
        use ListedConnector::{Absent, Connected, Disabled};
        use SendOutcome::{NotSent, Unconfirmed};
        let off = Ok(Disabled { signs_in: false });
        let (as_set, sent) = (|config| WantedConnector::As(spec(config)), SendOutcome::Ok);
        // What it says, how the connector is wanted, what becomes of `PUT` and `connect`; what is done, and what follows.
        type Turn<'a> = (
            Vec<Result<ListedConnector, Unsaid>>,
            WantedConnector,
            [SendOutcome; 2],
            &'a [&'static str],
            Result<FollowUp, Unsaid>,
        );
        let turns: [(&str, Vec<Turn<'_>>); 8] = [
            (
                "one that is not there is told once, and then it is there",
                vec![
                    (vec![Ok(Absent), Ok(Connected)], as_set("1"), [sent; 2], &["look", "put", "look"], Ok(Done)),
                    (vec![Ok(Connected)], as_set("1"), [sent; 2], &["look"], Ok(Done)),
                ],
            ),
            (
                "one that is there and does not run is started",
                vec![(vec![Ok(Absent), off], as_set("1"), [sent; 2], &["look", "put", "look", "connect"], Ok(Done))],
            ),
            (
                "nobody knows whether it was told",
                vec![
                    (vec![Ok(Absent)], as_set("1"), [Unconfirmed, sent], &["look", "put"], Ok(AskAgain)),
                    (vec![Ok(Absent)], as_set("1"), [sent; 2], &["look"], Ok(Unclear)),
                ],
            ),
            (
                "it was told, and then said nothing: it is started, and not told once more",
                vec![
                    (
                        vec![Ok(Absent), Err(Unsaid::Silence)],
                        as_set("1"),
                        [sent; 2],
                        &["look", "put", "look"],
                        Ok(AskAgain),
                    ),
                    (vec![off], as_set("1"), [sent, Unconfirmed], &["look", "connect"], Ok(AskAgain)),
                ],
            ),
            (
                "nothing was sent: it is told the next time",
                vec![
                    (vec![Ok(Absent)], as_set("1"), [NotSent, sent], &["look", "put"], Ok(AskAgain)),
                    (vec![Ok(Absent), Ok(Connected)], as_set("1"), [sent; 2], &["look", "put", "look"], Ok(Done)),
                ],
            ),
            (
                "the one before does not go, or nobody says that it went: no other runs beside it",
                vec![
                    (vec![Ok(Absent), Ok(Connected)], as_set("1"), [sent; 2], &["look", "put", "look"], Ok(Done)),
                    (
                        vec![Ok(Connected), Err(Unsaid::Silence)],
                        as_set("2"),
                        [sent; 2],
                        &["look", "take off", "look"],
                        Ok(AskAgain),
                    ),
                    (
                        vec![Ok(Connected), Ok(Connected)],
                        as_set("2"),
                        [sent; 2],
                        &["look", "take off", "look"],
                        Ok(Unclear),
                    ),
                    (
                        vec![Ok(Connected), Ok(Absent), Ok(Connected)],
                        as_set("2"),
                        [sent; 2],
                        &["look", "take off", "look", "put", "look"],
                        Ok(Done),
                    ),
                ],
            ),
            (
                "what it is started with is gone: it ends, once, and one that nobody was told of is left alone",
                vec![
                    (vec![Ok(Connected)], WantedConnector::Incomplete, [sent; 2], &["look"], Ok(Done)),
                    (vec![Ok(Absent), Ok(Connected)], as_set("1"), [sent; 2], &["look", "put", "look"], Ok(Done)),
                    (vec![Ok(Connected)], WantedConnector::Incomplete, [sent; 2], &["look", "take off"], Ok(Done)),
                    (vec![Ok(Connected)], WantedConnector::Incomplete, [sent; 2], &["look"], Ok(Done)),
                ],
            ),
            (
                "an engine that refuses to be looked at is told nothing",
                vec![
                    (vec![Err(Unsaid::Refusal)], as_set("1"), [sent; 2], &["look"], Err(Unsaid::Refusal)),
                    (vec![Ok(Absent)], WantedConnector::Untold, [sent; 2], &["look"], Ok(Done)),
                ],
            ),
        ];
        for (what, turns) in turns {
            let known = Mutex::new(ConnectorRegistrations::default());
            for (turn, (says, wanted, [put, connect], done, follows)) in turns.into_iter().enumerate() {
                let has_what_was_taken_back = false;
                let (says, done_here) = (says.into(), Vec::new());
                let mut engine =
                    Engine { known: &known, says, wanted, has_what_was_taken_back, put, connect, done: done_here };
                let next = ConnectorRegistrations::enable(&known, &place(), EnableReason::Automatic, &mut engine);
                assert_eq!((&*engine.done, next), (done, follows), "{what}, {turn}");
            }
        }
    }

    /// A process could still write where the user took a folder back, and a service elsewhere could not.
    #[test]
    fn a_process_waits_for_the_next_engine_while_this_one_has_a_folder_the_user_took_back() {
        for (is_remote, done, follows) in
            [(false, &["look"][..], FollowUp::AskAgain), (true, &["look", "put", "look"], FollowUp::Done)]
        {
            let known = Mutex::new(ConnectorRegistrations::default());
            let mut engine = Engine {
                known: &known,
                says: VecDeque::from([Ok(ListedConnector::Absent), Ok(ListedConnector::Connected)]),
                wanted: WantedConnector::As(ConnectorSpec { is_remote, ..spec("1") }),
                has_what_was_taken_back: true,
                put: SendOutcome::Ok,
                connect: SendOutcome::Ok,
                done: Vec::new(),
            };
            let next = ConnectorRegistrations::enable(&known, &place(), EnableReason::Automatic, &mut engine);
            assert_eq!((&*engine.done, next), (done, Ok(follows)), "{is_remote}");
        }
    }
}
