//! Until when a turn keeps the engine it runs on.
//!
//! An engine nothing holds is given up. What holds one is the host's: here it is kept for as long as the turn needs it, and
//! handed back when that is over.

use std::collections::{BTreeMap, BTreeSet};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{EngineGeneration, MessageId, SessionId};
use codepuppy_session::ReconcileOutcome;

use crate::life::Need;

/// How long a turn waits at most for what holds an engine that takes work and runs no turn. A read is over by then. A task
/// of a connector or the slides may go on for minutes, and the turn begins beside them.
const HOLD_WAIT: Duration = Duration::from_secs(3);

/// Before the next engine is asked for, where the one there was takes nothing new.
const NEXT_ENGINE: Duration = Duration::from_millis(10);

/// Has one turn of the user begin on the engine that takes it, for a thread that may wait. `begins` has it begin on the one
/// there is, or comes to `None` where that takes nothing new by now, which was left as it was. Then the next one is asked
/// for: no later than `within`, and not for a turn that `moves` to the next engine by itself. `None` where none took it, or
/// none could be asked.
pub fn begins_on_the_next<T, E>(
    within: Duration,
    moves: impl Fn() -> bool,
    mut begins: impl FnMut() -> Result<Option<T>, E>,
) -> Option<T> {
    let until = Instant::now() + within;
    while Instant::now() < until && !moves() {
        let begun = begins().ok()?;
        if begun.is_some() {
            return begun;
        }
        thread::sleep(NEXT_ENGINE);
    }
    None
}

/// The turns that keep an engine now, one of each session.
pub struct RunningTurns<H>(BTreeMap<SessionId, RunningTurn<H>>);

/// The engine a turn keeps: one that runs, until an event of the same generation ends it, or one
/// that a prompt may have started, until it is known that the engine never took that prompt.
struct RunningTurn<H> {
    generation: EngineGeneration,
    held: H,
    /// The engine is known to run it.
    runs: bool,
    /// The user sent a prompt for it from here.
    prompted: bool,
    /// The prompts sent for it that the engine is not known to have taken.
    unconfirmed: BTreeSet<MessageId>,
}

impl<H> Default for RunningTurns<H> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<H> RunningTurns<H> {
    /// Keeps the engine of `generation` for the turn of `session`: one that runs, or the one that `sent` may start. `hold`
    /// is asked to hold it where the turn was not known, and says no where that engine is gone. Returns whether the turn is
    /// new, and what is to be given back: a turn on a later engine takes the place of what an earlier one left.
    pub fn keep(
        &mut self,
        session: &SessionId,
        generation: EngineGeneration,
        sent: Option<&MessageId>,
        hold: impl FnOnce() -> Option<H>,
    ) -> (bool, Option<H>) {
        if let Some(turn) = self.0.get_mut(session).filter(|turn| turn.generation >= generation) {
            if turn.generation == generation {
                turn.runs |= sent.is_none();
                turn.prompted |= sent.is_some();
                turn.unconfirmed.extend(sent.cloned());
            }
            return (false, None);
        }
        let Some(held) = hold() else { return (false, None) };
        let (runs, prompted, unconfirmed) = (sent.is_none(), sent.is_some(), sent.cloned().into_iter().collect());
        let turn = RunningTurn { generation, held, runs, prompted, unconfirmed };
        (true, self.0.insert(session.clone(), turn).map(|earlier| earlier.held))
    }

    /// What is known now of the prompt `message` of `session`. A turn the engine took no prompt of
    /// does not run and keeps nothing; while that is not known, its engine stays.
    pub fn prompt_found(&mut self, session: &SessionId, message: &MessageId, outcome: ReconcileOutcome) -> Option<H> {
        // The turn may have ended before the answer to its prompt came.
        let turn = self.0.get_mut(session).filter(|turn| turn.unconfirmed.contains(message))?;
        match outcome {
            ReconcileOutcome::StillUnknown => return None,
            ReconcileOutcome::Accepted => turn.runs = true,
            ReconcileOutcome::Absent => {}
        }
        turn.unconfirmed.remove(message);
        let is_over = !turn.runs && turn.unconfirmed.is_empty();
        is_over.then(|| self.settled(session)).flatten()
    }

    /// The turn of `session` on the engine of `generation` ended. A turn on another engine goes on.
    pub fn ended_in(&mut self, session: &SessionId, generation: EngineGeneration) -> Option<H> {
        let is_that_one = self.0.get(session).is_some_and(|turn| turn.generation == generation);
        is_that_one.then(|| self.settled(session)).flatten()
    }

    /// The work of `session` is over, whichever engine it ran on.
    pub fn settled(&mut self, session: &SessionId) -> Option<H> {
        self.0.remove(session).map(|turn| turn.held)
    }

    /// The engine of `generation` ended, and every turn on it.
    pub fn engine_ended(&mut self, generation: EngineGeneration) -> Vec<H> {
        self.0.extract_if(.., |_, turn| turn.generation == generation).map(|(_, turn)| turn.held).collect()
    }

    /// Nothing is kept any more: every engine there was is let go.
    pub fn forget_all(&mut self) {
        self.0.clear();
    }

    /// Whether the user sent a prompt from here for the turn of `session`.
    pub fn is_prompted(&self, session: &SessionId) -> bool {
        self.0.get(session).is_some_and(|turn| turn.prompted)
    }

    pub fn sessions(&self) -> impl Iterator<Item = &SessionId> {
        self.0.keys()
    }

    /// Whether what is to begin after it `waited` goes on waiting for what holds an engine that takes work: a turn would
    /// run without what the user changed before they sent it. It waits for no other turn, which may take long.
    pub fn is_waited_for(&self, need: Need, waited: Duration) -> bool {
        need == Need::Turn && waited < HOLD_WAIT && self.0.is_empty()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const FIRST: EngineGeneration = EngineGeneration::new(1);
    const NEXT: EngineGeneration = EngineGeneration::new(2);

    fn chat() -> SessionId {
        SessionId::new("ses_1").unwrap()
    }

    fn sent(id: &str) -> MessageId {
        MessageId::new(id).unwrap()
    }

    /// Red where the turn is given up with the engine that takes nothing new, or is begun once more after it was: what the
    /// user asked for would not happen, or happen twice.
    #[test]
    fn a_turn_begins_once_and_on_the_next_engine_where_the_one_before_takes_nothing_new() {
        let asked = Cell::new(0);
        let asks = |is_there: bool, takes: u32| {
            asked.set(asked.get() + 1);
            if is_there { Ok((asked.get() == takes).then_some("begun")) } else { Err(()) }
        };
        let long = Duration::from_secs(60);
        assert_eq!((begins_on_the_next(long, || false, || asks(true, 3)), asked.take()), (Some("begun"), 3));
        assert_eq!(
            (begins_on_the_next(long, || asked.get() == 2, || asks(true, 9)), asked.take()),
            (None, 2),
            "it moves"
        );
        assert_eq!((begins_on_the_next(long, || false, || asks(false, 1)), asked.take()), (None, 1), "there is none");
        assert_eq!((begins_on_the_next(Duration::ZERO, || false, || asks(true, 1)), asked.take()), (None, 0));
    }

    /// Red where any end counts: an engine that was replaced would end the turn that runs on the one after it, and nothing
    /// would hold that.
    #[test]
    fn a_turn_keeps_its_engine_until_that_very_engine_ends_it() {
        let mut turns = RunningTurns::default();
        assert_eq!(turns.keep(&chat(), FIRST, None, || None), (false, None), "that engine is gone");
        assert_eq!(turns.keep(&chat(), FIRST, None, || Some("first")), (true, None));
        assert_eq!(turns.keep(&chat(), FIRST, None, || Some("again")), (false, None), "it has it");
        assert_eq!(turns.keep(&chat(), NEXT, None, || Some("next")), (true, Some("first")));
        assert_eq!((turns.ended_in(&chat(), FIRST), turns.engine_ended(FIRST)), (None, vec![]));
        assert_eq!(turns.sessions().count(), 1);
        assert_eq!((turns.ended_in(&chat(), NEXT), turns.settled(&chat())), (Some("next"), None));
        turns.keep(&chat(), NEXT, None, || Some("last"));
        assert_eq!((turns.engine_ended(NEXT), turns.sessions().count()), (vec!["last"], 0));
    }

    /// Red where a prompt without an answer counts as one the engine never had: the engine would be given up while it may
    /// work on it. And where one it is known not to have keeps the engine for good.
    #[test]
    fn a_prompt_keeps_the_engine_until_it_is_known_that_it_started_nothing() {
        let mut turns = RunningTurns::default();
        let [first, second] = ["msg_1", "msg_2"].map(sent);
        assert_eq!(turns.keep(&chat(), FIRST, Some(&first), || Some("held")), (true, None));
        turns.keep(&chat(), FIRST, Some(&second), || None);
        assert!(turns.is_prompted(&chat()));
        assert_eq!(turns.prompt_found(&chat(), &first, ReconcileOutcome::StillUnknown), None);
        assert_eq!(turns.prompt_found(&chat(), &first, ReconcileOutcome::Absent), None, "the second may run");
        assert_eq!(turns.prompt_found(&chat(), &second, ReconcileOutcome::Absent), Some("held"));

        turns.keep(&chat(), FIRST, Some(&first), || Some("held"));
        assert_eq!(turns.prompt_found(&chat(), &first, ReconcileOutcome::Accepted), None);
        assert_eq!(turns.prompt_found(&chat(), &first, ReconcileOutcome::Absent), None, "it was told already");
        assert_eq!(turns.ended_in(&chat(), FIRST), Some("held"), "it runs until its end");
    }

    /// Red where a turn waits for as long as an engine is held: it would not begin while a task of a connector goes on.
    #[test]
    fn the_next_turn_waits_for_a_read_and_neither_for_long_nor_for_another_turn() {
        let mut turns = RunningTurns::default();
        let almost = HOLD_WAIT.checked_sub(Duration::from_millis(1)).unwrap();
        assert!(turns.is_waited_for(Need::Turn, almost));
        assert!(!turns.is_waited_for(Need::Turn, HOLD_WAIT) && !turns.is_waited_for(Need::Look, Duration::ZERO));
        turns.keep(&chat(), FIRST, None, || Some("held"));
        assert!(!turns.is_waited_for(Need::Turn, Duration::ZERO));
    }
}
