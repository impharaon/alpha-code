//! What begins a turn without a message of its own: a summary, and a message that waits in the engine and is sent now.
//! It has its place among what was pressed in its chat, as a message has ([`crate::plan_outgoing_steps`]), and none
//! among what was pressed in another one.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::WindowId;

use crate::outgoing::{ChatWas, may_call};
use crate::timeline::{ExecutionStatus, SessionTimeline};
use crate::{EngineControl, OutgoingRecord, Press, SessionService, Snapshot};

/// One such press, or another one that was made behind it in its chat, until the engine answered it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TurnAsked {
    window: Option<WindowId>,
    pub(crate) control: EngineControl,
    /// The last press of send before it.
    after: Press,
    /// The engine is being asked for it.
    is_out: bool,
}

impl TurnAsked {
    /// Whether the message `rec` of its chat comes before it and is still to reach the engine. A message that is sent now
    /// goes before those that wait, and one that rests waits for the user. A command is with the engine as long as it runs.
    fn is_behind(&self, rec: &OutgoingRecord) -> bool {
        matches!(self.control, EngineControl::Compact { .. })
            && rec.submission.session_id.as_ref() == self.control.place_in()
            && rec.pressed <= self.after
            && (rec.goes_out() && !rec.is_backing_off() || rec.is_being_sent() && !may_call(&rec.submission))
    }
}

impl Snapshot {
    /// Whether something that begins a turn was pressed before the message `rec` in its chat, and the engine has not
    /// answered that yet.
    pub fn follows_a_turn(&self, rec: &OutgoingRecord) -> bool {
        let chat = rec.submission.session_id.as_ref();
        self.turns.iter().any(|asked| asked.control.place_in() == chat && asked.after < rec.pressed)
    }

    /// How the chat of the message `rec` is as that is sent.
    pub(crate) fn chat_is(&self, rec: &OutgoingRecord) -> ChatWas {
        let chat = rec.submission.session_id.as_ref();
        let timeline = chat.and_then(|chat| self.timeline(chat));
        if self.follows_a_turn(rec)
            || chat.is_some_and(|chat| self.call_in(chat).is_some())
            || timeline.is_some_and(SessionTimeline::is_at_work)
        {
            return ChatWas::AtWork;
        }
        let silent = timeline.filter(|chat| matches!(chat.status(), ExecutionStatus::Disconnected { .. }));
        silent.and_then(SessionTimeline::generation).map_or(ChatWas::AtRest, ChatWas::CutOff)
    }
}

impl SessionService {
    /// `control` was pressed in `window`. Returns whether it has its place here: then [`Self::next_turn`] says when it
    /// goes out, and else it goes to the engine at once.
    pub fn turn_asked(&mut self, window: Option<WindowId>, control: &EngineControl) -> bool {
        let Some(chat) = control.place_in() else { return false };
        let snapshot = &mut self.snapshot;
        let begins = control.goes_on_in().is_some();
        if !begins && !snapshot.turns.iter().any(|asked| asked.control.place_in() == Some(chat)) {
            return false;
        }
        let after = snapshot.unsent.pressed_last();
        snapshot.turns.push(TurnAsked { window, control: control.clone(), after, is_out: false });
        true
    }

    /// The next of them that the engine is to be asked for now, one at a time in each chat.
    pub fn next_turn(&mut self) -> Option<(Option<WindowId>, EngineControl)> {
        let Snapshot { turns, outgoing, .. } = &mut self.snapshot;
        let mut chats = BTreeSet::new();
        let next = turns.iter_mut().find(|asked| {
            let is_first = chats.insert(asked.control.place_in().cloned());
            is_first && !asked.is_out && !outgoing.values().any(|rec| asked.is_behind(rec))
        })?;
        next.is_out = true;
        Some((next.window, next.control.clone()))
    }

    /// The engine has answered `control`, or never will.
    pub fn turn_answered(&mut self, control: &EngineControl) {
        let turns = &mut self.snapshot.turns;
        if let Some(at) = turns.iter().position(|asked| asked.is_out && &asked.control == control) {
            turns.remove(at);
        }
    }
}
