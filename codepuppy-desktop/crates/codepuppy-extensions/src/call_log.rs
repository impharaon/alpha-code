//! The calls of the connectors of a package as its page shows them: the newest first, more of them as the user asks
//! for more, and read anew each time the page turns to them.
//!
//! The engine keeps them with the messages of the conversations and nobody writes them down a second time, so all of
//! those are read for a connector that is seldom called. That goes a few answers of the engine at a time: what was
//! found stands on the page meanwhile, what else the engine is asked does not wait for the rest, and nothing more is
//! read once the page shows something else.

use std::collections::BTreeSet;
use std::ops::Range;

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory};
use codepuppy_contracts::primitives::UtcTimestamp;

/// How many calls a page begins with, and how many more it has after each press.
const CALLS: usize = 50;
/// How many answers of the engine one turn takes.
const ANSWERS: usize = 4;

/// How a call went, and for how many milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallEnd {
    Running,
    Done(Option<u64>),
    Failed(Option<u64>),
}

/// One call of a tool of a connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorCall {
    /// What the engine calls the connector.
    pub connector: String,
    pub tool: String,
    pub at: UtcTimestamp,
    pub end: CallEnd,
}

/// Reads calls from where they are kept, as far back as it is asked to.
pub trait CallReader {
    /// Those no call that was not read yet can come before, the newest first.
    fn calls(&self) -> &[ConnectorCall];
    /// Whether there are no others.
    fn is_complete(&self) -> bool;
}

/// Whose calls a page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallsOf {
    pub account: AccountEpoch,
    /// The project whose conversations count: a connector of the same name may be another service in another one.
    /// `None` for all of them.
    pub project: Option<CanonicalDirectory>,
    pub connectors: BTreeSet<String>,
}

/// One turn of reading them.
#[derive(Debug)]
pub struct CallTurn<R> {
    pub number: u64,
    pub of: CallsOf,
    /// Where it goes on; `None` begins with the newest.
    pub reader: Option<R>,
    /// How many of them there are to be.
    pub newest: usize,
    /// One of these is taken for each answer of the engine, and the turn ends with the last.
    pub answers: Range<usize>,
}

/// How the read stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stand {
    /// The next turn is to be taken.
    Due,
    /// It is on its way.
    Running,
    Failed,
    Done,
}

/// What a page has of the calls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallLog<R> {
    /// The page is turned to them.
    is_open: bool,
    /// Whose they are.
    of: Option<CallsOf>,
    reader: Option<R>,
    newest: usize,
    stand: Stand,
    /// The turn that was begun last. What came of one before it is not for this page any more.
    number: u64,
}

impl<R> Default for CallLog<R> {
    fn default() -> Self {
        Self { is_open: false, of: None, reader: None, newest: CALLS, stand: Stand::Due, number: 0 }
    }
}

impl<R: CallReader + Clone> CallLog<R> {
    pub const fn is_open(&self) -> bool {
        self.is_open
    }

    /// The page turns to them.
    pub const fn open(&mut self) {
        self.is_open = true;
    }

    /// The page turns to something else: what was read is forgotten.
    pub fn close(&mut self) {
        *self = Self { number: self.number, ..Self::default() };
    }

    /// The user wants more of them than there are on the page.
    pub fn more(&mut self) {
        if self.stand == Stand::Done && self.has_more() {
            (self.newest, self.stand) = (self.newest + CALLS, Stand::Due);
        }
    }

    /// The user wants those that could not be read: anew, for the engine may be another one by now.
    pub fn again(&mut self) {
        if self.stand == Stand::Failed {
            (self.reader, self.stand) = (None, Stand::Due);
        }
    }

    /// The turn that is to be taken now, for a page that shows the calls `of`, or `None` while it shows nothing of the
    /// kind. Those of somebody else are forgotten, and for no connector nothing is read.
    pub fn turn(&mut self, of: Option<CallsOf>) -> Option<CallTurn<R>> {
        let of = of.filter(|of| self.is_open && !of.connectors.is_empty());
        if self.of != of {
            *self = Self { is_open: self.is_open, of, number: self.number, ..Self::default() };
        }
        let of = self.of.clone().filter(|_| self.stand == Stand::Due)?;
        (self.stand, self.number) = (Stand::Running, self.number + 1);
        let (number, reader, newest) = (self.number, self.reader.clone(), self.newest);
        Some(CallTurn { number, of, reader, newest, answers: 0..ANSWERS })
    }

    /// The turn `number` ended with what `reader` has by now, which stays when the engine did not answer.
    pub fn ended(&mut self, number: u64, reader: R, is_answered: bool) {
        if self.waits_for(number) {
            let has_enough = reader.is_complete() || reader.calls().len() >= self.newest;
            self.stand = match (is_answered, has_enough) {
                (false, _) => Stand::Failed,
                (true, false) => Stand::Due,
                (true, true) => Stand::Done,
            };
            self.reader = Some(reader);
        }
    }

    /// Nobody hears how the turn `number` ends.
    pub fn lost(&mut self, number: u64) {
        if self.waits_for(number) {
            self.stand = Stand::Failed;
        }
    }

    fn waits_for(&self, number: u64) -> bool {
        self.stand == Stand::Running && self.number == number
    }

    /// What the page shows, the newest first.
    pub fn calls(&self) -> &[ConnectorCall] {
        let all = self.reader.as_ref().map(CallReader::calls).unwrap_or_default();
        &all[..all.len().min(self.newest)]
    }

    /// Whether there are others, or may be.
    pub fn has_more(&self) -> bool {
        self.reader.as_ref().is_some_and(|reader| !reader.is_complete() || reader.calls().len() > self.newest)
    }

    pub const fn is_reading(&self) -> bool {
        matches!(self.stand, Stand::Due | Stand::Running)
    }

    pub const fn is_unread(&self) -> bool {
        matches!(self.stand, Stand::Failed)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// An engine that has `all` calls and gives `each` of them with an answer.
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Kept {
        all: Vec<ConnectorCall>,
        each: usize,
        read: usize,
    }

    impl CallReader for Kept {
        fn calls(&self) -> &[ConnectorCall] {
            &self.all[..self.read]
        }

        fn is_complete(&self) -> bool {
            self.read == self.all.len()
        }
    }

    impl Kept {
        fn new(all: usize, each: usize) -> Self {
            let call = |at: usize| ConnectorCall {
                connector: String::from("notes"),
                tool: format!("call {at}"),
                at: UtcTimestamp::from_epoch_millis(i64::try_from(1_000_000 - at).unwrap()),
                end: CallEnd::Done(Some(12)),
            };
            Self { all: (0..all).map(call).collect(), each, read: 0 }
        }

        /// Reads as the reader of the engine does.
        fn read(&mut self, newest: usize, mut answers: Range<usize>) {
            while !self.is_complete() && self.read < newest && answers.next().is_some() {
                self.read = (self.read + self.each).min(self.all.len());
            }
        }
    }

    fn of(account: u64, project: &str) -> CallsOf {
        CallsOf {
            account: AccountEpoch::new(account),
            project: Some(CanonicalDirectory::new(project).unwrap()),
            connectors: BTreeSet::from([String::from("notes")]),
        }
    }

    /// Takes `turn` from `engine`: its number, and what is read by then.
    fn takes(engine: &Kept, turn: CallTurn<Kept>) -> (u64, Kept) {
        let mut reader = turn.reader.unwrap_or_else(|| engine.clone());
        reader.read(turn.newest, turn.answers);
        (turn.number, reader)
    }

    /// Takes the turns that are due, one after the other, from `engine`. How many there were.
    fn reads(log: &mut CallLog<Kept>, of: &CallsOf, engine: &Kept) -> usize {
        let mut turns = 0;
        while let Some(turn) = log.turn(Some(of.clone())) {
            let (number, reader) = takes(engine, turn);
            log.ended(number, reader, true);
            turns += 1;
        }
        turns
    }

    /// How a turn goes wrong.
    type End = fn(&mut CallLog<Kept>, CallTurn<Kept>);

    /// How many are on the page, whether there are others, and whether they are being read.
    fn page(log: &CallLog<Kept>) -> (usize, bool, bool) {
        (log.calls().len(), log.has_more(), log.is_reading())
    }

    #[test]
    fn a_page_begins_with_the_newest_and_has_as_many_more_after_each_press() {
        let (engine, of) = (Kept::new(120, 200), of(1, "/tmp/notes"));
        let mut log = CallLog::default();
        assert!(log.turn(Some(of.clone())).is_none(), "nobody looks at them");

        log.open();
        assert_eq!((log.is_reading(), reads(&mut log, &of, &engine)), (true, 1));
        assert_eq!((page(&log), log.calls()[0].tool.as_str()), ((50, true, false), "call 0"));
        for (press, shown) in [(1, (100, true, false)), (2, (120, false, false)), (3, (120, false, false))] {
            log.more();
            reads(&mut log, &of, &engine);
            assert_eq!(page(&log), shown, "after press {press}");
        }

        // Turned to again it begins with the newest once more, and those of this moment.
        log.close();
        assert_eq!((page(&log), log.is_open()), ((0, false, true), false));
        log.open();
        reads(&mut log, &of, &Kept::new(3, 200));
        assert_eq!(page(&log), (3, false, false));
    }

    #[test]
    fn a_turn_takes_a_few_answers_and_what_was_found_stands_meanwhile() {
        let (engine, of) = (Kept::new(70, 5), of(1, "/tmp/notes"));
        let mut log = CallLog::default();
        log.open();
        let turn = log.turn(Some(of.clone())).unwrap();
        assert!(log.turn(Some(of.clone())).is_none(), "one at a time");
        let (number, reader) = takes(&engine, turn);
        log.ended(number, reader, true);
        assert_eq!(page(&log), (5 * ANSWERS, true, true), "it goes on");
        log.more();
        assert_eq!(
            (reads(&mut log, &of, &engine), page(&log)),
            (2, (50, true, false)),
            "a press meanwhile asks for no more"
        );
    }

    #[test]
    fn what_was_read_for_somebody_else_is_not_on_the_page() {
        let (engine, first) = (Kept::new(60, 200), of(1, "/tmp/notes"));
        let mut read = engine.clone();
        read.read(usize::MAX, 0..1);
        let of_another = [of(2, "/tmp/notes"), of(1, "/tmp/other"), CallsOf { project: None, ..first.clone() }];
        // The package lost its connector, or the page shows none any more.
        let of_nobody = [Some(CallsOf { connectors: BTreeSet::new(), ..first.clone() }), None];
        for next in of_another.map(Some).into_iter().chain(of_nobody) {
            let is_asked = next.as_ref().is_some_and(|of| !of.connectors.is_empty());
            let mut log = CallLog::default();
            log.open();
            reads(&mut log, &first, &engine);
            log.more();
            let turn = log.turn(Some(first.clone())).unwrap();
            let after = log.turn(next.clone());
            assert_eq!((after.is_some(), log.calls().len()), (is_asked, 0), "{next:?}");
            assert!(after.is_none_or(|after| after.reader.is_none() && Some(after.of) == next));
            log.ended(turn.number, read.clone(), true);
            assert_eq!(page(&log), (0, false, true), "what comes of the turn before is not for {next:?}");
            // The page shows the first ones once more: they are read anew.
            reads(&mut log, &first, &engine);
            assert_eq!(page(&log), (50, true, false));
        }
    }

    #[test]
    fn what_was_read_stays_when_the_engine_does_not_answer_and_a_press_reads_anew() {
        let (engine, of) = (Kept::new(80, 200), of(1, "/tmp/notes"));
        let mut log = CallLog::default();
        log.open();
        let ends: [End; 2] =
            [|log, turn| log.ended(turn.number, turn.reader.unwrap(), false), |log, turn| log.lost(turn.number)];
        for end in ends {
            reads(&mut log, &of, &engine);
            log.more();
            let turn = log.turn(Some(of.clone())).unwrap();
            end(&mut log, turn);
            assert_eq!((log.is_unread(), log.calls().len() >= 50, log.is_reading()), (true, true, false));
            log.more();
            assert!(log.turn(Some(of.clone())).is_none(), "it waits for the user to say so");
            log.again();
            let turn = log.turn(Some(of.clone())).unwrap();
            assert!(turn.reader.is_none() && !log.is_unread());
            let (number, reader) = takes(&engine, turn);
            log.ended(number, reader, true);
            assert_eq!(page(&log), (80, false, false), "as many as were asked for before");
            log.close();
            log.open();
        }
    }
}
