//! Which turns the user stopped. The engine stores only that a turn was stopped, and says by whom once, as it happens. So
//! that is kept here, on this computer, from the press on. A turn nobody can say that of was cut off.

use codepuppy_contracts::entities::{SessionId, TurnId};
use serde::{Deserialize, Serialize};

use crate::Snapshot;
use crate::timeline::{PartContent, StoppedPart, TimelineMessage};

/// How many turns are kept, as the released client does. The oldest go first.
const IN_ALL: usize = 128;

/// A turn the user stopped, for as long as it is kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoppedTurn {
    pub(crate) chat: SessionId,
    turn: TurnId,
}

/// `turns` without those there is no room for.
fn within_bounds(turns: &mut Vec<StoppedTurn>) {
    turns.drain(..turns.len().saturating_sub(IN_ALL));
}

/// The turns an earlier run kept, and since then those of this one.
pub(crate) fn go_on_with(mut earlier: Vec<StoppedTurn>, turns: &mut Vec<StoppedTurn>) {
    earlier.retain(|of| !turns.contains(of));
    earlier.append(turns);
    within_bounds(&mut earlier);
    *turns = earlier;
}

/// Whether the engine said of `message`, in this run, that the user stopped it.
fn is_told_of(message: &TimelineMessage) -> bool {
    message.parts.iter().any(|part| matches!(part.content, PartContent::Stopped(StoppedPart { by_user: true })))
}

impl Snapshot {
    /// Whether the user stopped the turn of `message`, in this run or an earlier one: as its engine said, or by the press
    /// where that was gone before it said anything.
    pub fn is_stopped_by_user(&self, message: &TimelineMessage) -> bool {
        let is_kept = |turn: &TurnId| self.unsent.stopped.iter().any(|of| of.turn == *turn);
        is_told_of(message) || message.turn_id.as_ref().is_some_and(is_kept)
    }

    /// The user stops `turn` of `chat`.
    pub(crate) fn user_stops(&mut self, chat: &SessionId, turn: TurnId) {
        let turns = &mut self.unsent.stopped;
        if !turns.iter().any(|of| of.turn == turn) {
            turns.push(StoppedTurn { chat: chat.clone(), turn });
            within_bounds(turns);
        }
    }

    /// The engine did not take the press that stops `turn` of `chat`, or nobody knows whether it did. The turn is the
    /// user's to stop again, unless the engine said meanwhile that they stopped it.
    pub(crate) fn stop_was_not_taken(&mut self, chat: &SessionId, turn: &TurnId) {
        self.unsent.stopped.retain(|of| of.turn != *turn);
        self.finds_who_stopped(chat);
    }

    /// Something was heard of `chat`: keeps which of its turns the user stopped, by what the engine said.
    pub(crate) fn finds_who_stopped(&mut self, chat: &SessionId) {
        let Some(timeline) = self.timelines.get(chat) else { return };
        let told = timeline.messages().iter().filter(|message| is_told_of(message));
        let turns: Vec<_> = told.filter_map(|message| message.turn_id.clone()).collect();
        turns.into_iter().for_each(|turn| self.user_stops(chat, turn));
    }
}
