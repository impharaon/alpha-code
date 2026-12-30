//! What begins a turn without a message of its own: a summary, and a message that waits in the engine and is sent now.
//! It has its place among what was pressed in its chat, as a message has ([`crate::plan_outgoing_steps`]), and none
//! among what was pressed in another one. What was pressed of the extensions is before every message that is sent after
//! it, whichever chat that is in: they all have one engine.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::WindowId;

use crate::outgoing::{ChatWas, may_call};
use crate::timeline::{ExecutionStatus, SessionTimeline};
use crate::{ControlFailure, DraftKey, EngineControl, OutgoingRecord, Press, SessionService, Snapshot};

/// What a message that waits here waits for, as the page says it and as [`crate::plan_outgoing_steps`] has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendWaits {
    /// An engine, or the models that offers. One is asked for or on its way, and the message goes out by itself.
    Engine,
    /// The disk, which did not take it: nothing goes out that the next run would not know of. It is tried again, and goes
    /// out by itself then.
    Disk,
    /// The end of something that was pressed before it. It goes out by itself then.
    Before,
    /// That what was pressed of the extensions before it is on record. It goes out by itself then, to an engine that has
    /// that, or without it where nothing came of the press.
    Extensions,
    /// The next message or press of the user in its chat. Nobody does anything for it until then.
    User,
    /// That the sign-in is read, or the user signs in: an earlier run sent it, or one before it. It goes on by itself
    /// then, if it is of that account.
    Account,
}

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

    /// Whether something was pressed of the extensions before the message `rec` that is not on record yet.
    fn follows_a_change(&self, rec: &OutgoingRecord) -> bool {
        self.changes.values().any(|after| *after < rec.pressed)
    }

    /// Whether the message `rec` waits for the end of something in its chat or of the extensions, or is a command and
    /// there is no way for one (`has_way`), for others are at work.
    pub fn has_to_follow(&self, rec: &OutgoingRecord, has_way: bool) -> bool {
        let chat = rec.submission.session_id.as_ref();
        self.follows_a_change(rec)
            || self.follows_a_turn(rec)
            || chat.is_some_and(|chat| self.call_in(chat).is_some())
            || may_call(&rec.submission) && !has_way
    }

    /// What the first message that waits here in the chat of `key` waits for. `None` when none waits.
    pub fn waits_in(&self, key: &DraftKey, has_way: bool) -> Option<SendWaits> {
        let mut of_chat = self.outgoing.values().filter(|rec| rec.belongs_to_chat(key));
        if of_chat.clone().any(OutgoingRecord::waits_for_account) {
            return Some(SendWaits::Account);
        }
        let rec = of_chat.find(|rec| rec.place.is_here())?;
        Some(match rec.waits_for_user() {
            true => SendWaits::User,
            false if self.follows_a_change(rec) => SendWaits::Extensions,
            false if self.has_to_follow(rec, has_way) => SendWaits::Before,
            false if rec.is_unwritten => SendWaits::Disk,
            false => SendWaits::Engine,
        })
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
    /// The press `change` of the extensions was taken, which the engines are to have what comes of. It is on record, or
    /// nothing came of it, with [`Self::change_ended`]: what is sent until then waits for that.
    pub fn change_begins(&mut self, change: u64) {
        let after = self.snapshot.unsent.pressed_last();
        self.snapshot.changes.insert(change, after);
    }

    /// The press `change` is over, whatever came of it.
    pub fn change_ended(&mut self, change: u64) {
        self.snapshot.changes.remove(&change);
    }

    /// `control` was pressed in `window`. Returns whether it has its place here: then [`Self::next_turn`] says when it
    /// goes out, and else it goes to the engine at once.
    pub fn turn_asked(&mut self, window: Option<WindowId>, control: &EngineControl) -> bool {
        let Some(chat) = control.place_in() else { return false };
        let snapshot = &mut self.snapshot;
        let begins = control.goes_on_in().is_some();
        if !begins && !snapshot.turns.iter().any(|asked| asked.control.place_in() == Some(chat)) {
            return false;
        }
        if begins {
            snapshot.engines.is_asked_whose(chat);
        }
        let after = snapshot.unsent.pressed_last();
        snapshot.turns.push(TurnAsked { window, control: control.clone(), after, is_out: false });
        true
    }

    /// The next of them that the engine is to be asked for now, one at a time in each chat.
    pub fn next_turn(&mut self) -> Option<(Option<WindowId>, EngineControl)> {
        let Snapshot { turns, outgoing, engines, .. } = &mut self.snapshot;
        // What is to be taken out of a chat, or may have to be, goes on with whatever begins there.
        let is_held = |asked: &TurnAsked| {
            let chat = asked.control.place_in().filter(|_| asked.control.goes_on_in().is_some());
            let is_open = |rec: &OutgoingRecord| {
                (rec.keeps_its_chat() || rec.is_being_taken_back()) && rec.submission.session_id.as_ref() == chat
            };
            chat.is_some_and(|chat| engines.left.contains_key(chat)) || chat.is_some() && outgoing.values().any(is_open)
        };
        let mut chats = BTreeSet::new();
        let next = turns.iter_mut().find(|asked| {
            let is_first = chats.insert(asked.control.place_in().cloned());
            is_first && !asked.is_out && !is_held(asked) && !outgoing.values().any(|rec| asked.is_behind(rec))
        })?;
        next.is_out = true;
        Some((next.window, next.control.clone()))
    }

    /// The engine has answered `control` with `result`, or never will.
    pub fn turn_answered(&mut self, control: &EngineControl, result: Result<(), ControlFailure>) {
        let turns = &mut self.snapshot.turns;
        if let Some(at) = turns.iter().position(|asked| asked.is_out && &asked.control == control) {
            turns.remove(at);
        }
        if let (EngineControl::Interrupt { session, turn: Some(turn) }, Err(_)) = (control, result) {
            self.snapshot.stop_was_not_taken(session, turn);
        }
    }
}
