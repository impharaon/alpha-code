//! What is done for the engines beside whoever reads their pipes, and what their host takes in of what they say.
//!
//! Nothing of it is refused because others are at work: it waits its turn, and ends only with its engine or the host. No
//! more is done at once than there are places, and no more waits than the engines themselves have open. What may take
//! minutes never has all the places: an engine gives up a question within seconds that waits behind that.

use std::collections::{HashSet, VecDeque};
use std::mem;
use std::sync::Mutex;

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_extensions::language_service::LanguageReport;

use crate::client::wire::lock;
use crate::sidecar_wire::{CheckAdmission, CloudRunAdmission, DocumentPlace, EngineHeartbeat, LaunchIdentity};

/// What an engine said, or moved under all of them, that the host takes in.
#[derive(Debug, PartialEq)]
pub enum EngineWord {
    /// Every engine works by the packages as they were with this change.
    Loaded(u64),
    /// One could not load them as they were with this one.
    NotLoaded(u64),
    /// A credential of a package was added, replaced or taken away.
    ConnectorsMoved,
    /// A sign of life, with what the host does not know yet.
    Lives(EngineHeartbeat),
    /// How a language service does.
    Language(LanguageReport),
    /// What it did with a cloud task that was over.
    CloudTask(CloudRunAdmission),
    /// This start of a connector stopped, and something may be written down of it.
    LaunchStopped(LaunchIdentity),
    /// What a chat did with a check it was told of.
    Check(DocumentPlace, CheckAdmission),
    /// A chat is open now that goes on with its checks.
    ChecksGoOn,
}

impl EngineWord {
    /// Whether it says anew how something stands that `older` says. What happened once has a word of its own each.
    fn replaces(&self, older: &Self) -> bool {
        match (self, older) {
            (Self::Loaded(new) | Self::NotLoaded(new), Self::Loaded(old) | Self::NotLoaded(old)) => new == old,
            (Self::Language(new), Self::Language(old)) => new.is_about(old),
            (Self::ConnectorsMoved, Self::ConnectorsMoved)
            | (Self::Lives(_), Self::Lives(_))
            | (Self::ChecksGoOn, Self::ChecksGoOn) => true,
            _ => false,
        }
    }

    /// Whether it is about nothing but the engine that said it. The others count also when that is gone.
    const fn ends_with_its_engine(&self) -> bool {
        matches!(self, Self::Lives(_) | Self::LaunchStopped(_) | Self::Check(..) | Self::ChecksGoOn)
    }
}

/// One piece of it, with what whoever does it needs for that.
#[derive(Debug, PartialEq)]
pub enum Turn<Q, H> {
    /// Goes beside everything else: it may wait for somebody for as long as that takes.
    Asked(Q),
    /// Goes after everything the same engine said before.
    Said(EngineWord, H),
}

struct Waiting<Q, H> {
    /// The engine it is of; `None` for what is said of all of them.
    of: Option<EngineGeneration>,
    turn: Turn<Q, H>,
    takes_minutes: bool,
}

/// What somebody is at, as far as something waits for the end of it.
#[derive(Clone, Copy, Default)]
enum Does {
    /// Nothing, or what is over soon.
    #[default]
    Soon,
    /// What may take minutes.
    Minutes,
    /// Takes in a word of this engine, or of all of them.
    Hears(Option<EngineGeneration>),
}

/// How many may be at work at once.
#[derive(Clone, Copy)]
struct Places {
    /// At what may take minutes.
    most: usize,
    /// Beside those, at anything else.
    more: usize,
}

struct State<Q, H> {
    waiting: VecDeque<Waiting<Q, H>>,
    /// Those of whom a word is being taken in.
    heard: HashSet<Option<EngineGeneration>>,
    /// How many are at it or were called for it.
    at_work: usize,
    /// How many of them are at what may take minutes.
    for_minutes: usize,
}

impl<Q, H> State<Q, H> {
    /// Where the oldest stands whose turn it is.
    fn next(&self, places: Places) -> Option<usize> {
        let is_next = |Waiting { of, turn, takes_minutes }: &Waiting<Q, H>| match turn {
            Turn::Asked(_) => !takes_minutes || self.for_minutes < places.most,
            Turn::Said(..) => !self.heard.contains(of),
        };
        self.waiting.iter().position(is_next)
    }

    /// Whether somebody is to come, who counts from here on.
    fn calls(&mut self, places: Places) -> bool {
        let is_called = self.at_work < places.most + places.more && self.next(places).is_some();
        self.at_work += usize::from(is_called);
        is_called
    }

    /// What somebody was at is over.
    fn is_over(&mut self, does: Does) {
        match does {
            Does::Soon => {}
            Does::Minutes => self.for_minutes = self.for_minutes.saturating_sub(1),
            Does::Hears(of) => {
                self.heard.remove(&of);
            }
        }
    }

    fn leaves(&mut self, does: Does) {
        self.is_over(does);
        self.at_work = self.at_work.saturating_sub(1);
    }
}

/// All of it in one line, the oldest first.
///
/// It begins no thread. Whoever puts something in is told whether somebody is to come for it, which is so unless there are
/// as many as may be: each of them looks once more before leaving.
pub struct Line<Q, H> {
    places: Places,
    state: Mutex<State<Q, H>>,
}

impl<Q, H> Line<Q, H> {
    /// A line for which `most` are at work at once.
    pub fn new(most: usize) -> Self {
        let state = State { waiting: VecDeque::new(), heard: HashSet::new(), at_work: 0, for_minutes: 0 };
        Self { places: Places { most, more: 0 }, state: Mutex::new(state) }
    }

    /// Beside those `more` are at work, but at nothing that [may take minutes](Self::asks_for_minutes).
    #[must_use]
    pub fn keeping(self, more: usize) -> Self {
        Self { places: Places { more, ..self.places }, ..self }
    }

    /// The engine `by` waits for `asked`, for seconds. Returns whether somebody is to come ([`Self::serve`]).
    pub fn asks(&self, by: EngineGeneration, asked: Q) -> bool {
        self.waits(by, asked, false)
    }

    /// The engine `by` waits for `asked` for as long as it takes, which may be minutes. Returns whether somebody is to come
    /// ([`Self::serve`]).
    pub fn asks_for_minutes(&self, by: EngineGeneration, asked: Q) -> bool {
        self.waits(by, asked, true)
    }

    fn waits(&self, by: EngineGeneration, asked: Q, takes_minutes: bool) -> bool {
        let mut state = lock(&self.state);
        state.waiting.push_back(Waiting { of: Some(by), turn: Turn::Asked(asked), takes_minutes });
        state.calls(self.places)
    }

    /// The engine `by` said `word`, or it is said of all of them. What it says anew takes the turn of what was said before.
    /// Returns whether somebody is to come ([`Self::serve`]).
    pub fn hears(&self, by: Option<EngineGeneration>, word: EngineWord, with: H) -> bool {
        let (is_called, _older) = {
            let mut state = lock(&self.state);
            let says_it = |waiting: &&mut Waiting<Q, H>| {
                waiting.of == by && matches!(&waiting.turn, Turn::Said(older, _) if word.replaces(older))
            };
            let older = state.waiting.iter_mut().find(says_it);
            let older = match older {
                Some(waiting) => Some(mem::replace(&mut waiting.turn, Turn::Said(word, with))),
                None => {
                    state.waiting.push_back(Waiting { of: by, turn: Turn::Said(word, with), takes_minutes: false });
                    None
                }
            };
            // Let go of only after the lock was.
            (state.calls(self.places), older)
        };
        is_called
    }

    /// Does what waits, the oldest first, for as long as there is something whose turn it is. For whoever was called.
    pub fn serve(&self, mut does: impl FnMut(Turn<Q, H>)) {
        let mut place = Place { line: self, does: Does::Soon, is_left: false };
        while let Some(turn) = place.next() {
            does(turn);
        }
    }

    /// Whether somebody is to come for what waits. Only where one who was called did not come, or broke off.
    pub fn calls(&self) -> bool {
        lock(&self.state).calls(self.places)
    }

    /// One who was called does not come. What waits goes on waiting for the next.
    pub fn nobody_comes(&self) {
        lock(&self.state).leaves(Does::Soon);
    }

    /// The engine `gone` ended: takes out what it waits for and what is about nothing but itself.
    pub fn ended(&self, gone: EngineGeneration) -> Vec<Turn<Q, H>> {
        let mut state = lock(&self.state);
        let ends = |Waiting { of, turn, .. }: &Waiting<Q, H>| {
            *of == Some(gone) && !matches!(turn, Turn::Said(word, _) if !word.ends_with_its_engine())
        };
        let (left, stays): (Vec<_>, Vec<_>) = mem::take(&mut state.waiting).into_iter().partition(ends);
        state.waiting = stays.into();
        left.into_iter().map(|waiting| waiting.turn).collect()
    }
}

/// The place of one who came. It is given up also where what is done there breaks off.
struct Place<'a, Q, H> {
    line: &'a Line<Q, H>,
    does: Does,
    is_left: bool,
}

impl<Q, H> Place<'_, Q, H> {
    /// The next one. Without any the place is given up in the same moment, so nothing comes in that nobody looks for.
    fn next(&mut self) -> Option<Turn<Q, H>> {
        let mut state = lock(&self.line.state);
        state.is_over(mem::take(&mut self.does));
        let next = state.next(self.line.places).and_then(|at| state.waiting.remove(at));
        let Some(Waiting { of, turn, takes_minutes }) = next else {
            self.is_left = true;
            state.leaves(Does::Soon);
            return None;
        };
        if matches!(turn, Turn::Said(..)) {
            state.heard.insert(of);
            self.does = Does::Hears(of);
        } else if takes_minutes {
            state.for_minutes += 1;
            self.does = Does::Minutes;
        }
        Some(turn)
    }
}

impl<Q, H> Drop for Place<'_, Q, H> {
    fn drop(&mut self) {
        if !self.is_left {
            lock(&self.line.state).leaves(mem::take(&mut self.does));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use codepuppy_contracts::entities::PackageId;
    use codepuppy_contracts::primitives::Sha256Digest;
    use codepuppy_extensions::language_service::LanguageState;

    use super::*;
    use crate::sidecar_wire::CloudRunStanding;

    const ONE: EngineGeneration = EngineGeneration::new(1);
    const OTHER: EngineGeneration = EngineGeneration::new(2);

    type Asks = Line<&'static str, ()>;

    fn said(turn: &Turn<&'static str, ()>) -> String {
        match turn {
            Turn::Asked(asked) => (*asked).to_owned(),
            Turn::Said(EngineWord::Loaded(change), ()) => format!("loaded {change}"),
            Turn::Said(EngineWord::NotLoaded(change), ()) => format!("not loaded {change}"),
            Turn::Said(EngineWord::CloudTask(task), ()) => task.run_id.clone(),
            Turn::Said(EngineWord::ConnectorsMoved, ()) => "connectors moved".to_owned(),
            Turn::Said(EngineWord::ChecksGoOn, ()) => "checks go on".to_owned(),
            Turn::Said(EngineWord::Language(report), ()) => format!("{} is {:?}", report.entry, report.state),
            Turn::Said(other, ()) => panic!("{other:?}"),
        }
    }

    /// Everything that whoever comes now does.
    fn done(line: &Asks) -> String {
        let mut done = Vec::new();
        line.serve(|turn| done.push(said(&turn)));
        done.join(", ")
    }

    /// Red where one more than there are places is refused, or waits for nobody: a connector would hear that nobody is
    /// signed in, and a plugin would be put away because the computer was busy.
    #[test]
    fn what_an_engine_asks_waits_for_a_place_and_is_done_in_its_turn() {
        let line = Asks::new(1);
        assert_eq!(["first", "second", "third"].map(|asked| line.asks(ONE, asked)), [true, false, false]);
        let mut done = Vec::new();
        line.serve(|turn| {
            done.push(said(&turn));
            if done.len() == 1 {
                assert!(!line.asks(OTHER, "asked meanwhile"), "the one that is here looks once more");
            }
        });
        assert_eq!(done.join(", "), "first, second, third, asked meanwhile");
        assert!(line.asks(ONE, "later") && !line.calls(), "the place is free again, and taken by who was called now");
    }

    /// Red where what takes minutes takes the last place too: the engine would have given up what it asked for seconds, and a
    /// yes of the user would be about nothing.
    #[test]
    fn what_takes_minutes_keeps_nothing_waiting_that_is_asked_for_seconds() {
        let line = Asks::new(1).keeping(1);
        assert!(line.asks_for_minutes(ONE, "an image"));
        let mut done = Vec::new();
        line.serve(|turn| {
            done.push(said(&turn));
            if done.len() == 1 {
                assert!(!line.asks_for_minutes(ONE, "a file"), "as many are at that as may be");
                assert!(line.asks(OTHER, "leave"), "somebody comes for this one, past what waits before it");
                assert_eq!(self::done(&line), "leave");
                assert!(line.hears(Some(ONE), EngineWord::ChecksGoOn, ()));
                assert_eq!(self::done(&line), "checks go on");
            }
        });
        assert_eq!(done.join(", "), "an image, a file");

        // Where one breaks off at that, the next is not one too few.
        line.asks_for_minutes(ONE, "breaks");
        assert!(catch_unwind(AssertUnwindSafe(|| line.serve(|turn| panic!("{}", said(&turn))))).is_err());
        assert!(line.asks_for_minutes(ONE, "another image"));
        assert_eq!(self::done(&line), "another image");
    }

    /// Red where two take in the words of one engine at once: a load that failed would count though the next one went well.
    #[test]
    fn the_words_of_one_engine_go_one_after_the_other_and_nothing_else_waits_for_them() {
        let line = Asks::new(3);
        assert!(line.hears(None, EngineWord::NotLoaded(1), ()));
        let mut done = Vec::new();
        line.serve(|turn| {
            done.push(said(&turn));
            if done.len() == 1 {
                assert!(!line.hears(None, EngineWord::Loaded(1), ()), "it is not its turn yet");
                assert!(line.hears(Some(ONE), EngineWord::ChecksGoOn, ()) && line.asks(ONE, "asked"));
                // Two more come, and neither takes in what follows the word that is being taken in.
                assert_eq!([self::done(&line), self::done(&line)].concat(), "checks go on, asked");
            }
        });
        assert_eq!(done.join(", "), "not loaded 1, loaded 1");
    }

    /// Red where every word is kept, or a newer one goes last: the page would show what has been over for long.
    #[test]
    fn a_newer_word_about_the_same_takes_the_turn_of_the_older() {
        let line = Asks::new(1);
        let report = |entry: &str, state| {
            let (package, digest) = (PackageId::new("acme:rust").unwrap(), Sha256Digest::hash_bytes(b"rust"));
            EngineWord::Language(LanguageReport {
                package,
                digest,
                entry: entry.to_owned(),
                name: "Rust".into(),
                state,
            })
        };
        line.hears(None, EngineWord::Loaded(1), ());
        line.hears(None, EngineWord::NotLoaded(2), ());
        line.hears(Some(ONE), report("a", LanguageState::On), ());
        line.hears(None, EngineWord::ConnectorsMoved, ());
        line.hears(None, EngineWord::ConnectorsMoved, ());
        line.hears(Some(ONE), report("b", LanguageState::On), ());
        line.hears(Some(ONE), report("a", LanguageState::Works), ());
        line.hears(None, EngineWord::Loaded(2), ());
        assert_eq!(done(&line), "loaded 1, loaded 2, a is Works, connectors moved, b is On");
    }

    /// Red where the end of an engine leaves in the line what it asked: what was reserved for that would never be free.
    #[test]
    fn what_an_ended_engine_waits_for_is_taken_out_and_what_counts_without_it_stays() {
        let line = Asks::new(1);
        let task = CloudRunAdmission {
            directory: "/work".into(),
            run_id: "the task went on".into(),
            status: CloudRunStanding::Admitted,
        };
        line.asks(ONE, "a container");
        line.hears(Some(ONE), EngineWord::ChecksGoOn, ());
        line.hears(Some(ONE), EngineWord::CloudTask(task), ());
        line.asks(OTHER, "of the next one");
        line.hears(None, EngineWord::Loaded(1), ());
        let left: Vec<_> = line.ended(ONE).iter().map(said).collect();
        assert_eq!(left.join(", "), "a container, checks go on");
        assert_eq!(done(&line), "the task went on, of the next one, loaded 1");
    }

    /// Red where the place of one who broke off, or never came, stays taken: with every such one fewer would be done at once,
    /// and what waits would wait for ever.
    #[test]
    fn where_one_breaks_off_or_does_not_come_the_next_is_called() {
        let line = Asks::new(1);
        assert!(line.asks(ONE, "breaks") && !line.hears(None, EngineWord::Loaded(1), ()));
        let breaks = || line.serve(|turn| panic!("{}", said(&turn)));
        assert!(catch_unwind(AssertUnwindSafe(breaks)).is_err());
        assert!(line.calls() && !line.calls(), "one is called for the rest");
        line.nobody_comes();
        assert!(line.calls(), "and another one where that one does not come");
        assert!(catch_unwind(AssertUnwindSafe(breaks)).is_err(), "it broke off at the word");
        line.hears(None, EngineWord::NotLoaded(1), ());
        assert_eq!(done(&line), "not loaded 1", "which nobody is at any more");
    }
}
