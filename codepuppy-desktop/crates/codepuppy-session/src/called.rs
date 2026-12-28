//! What the user called by its name after a `/`, and which message of the chat that is. The engine keeps a skill with
//! the message that called it. Of a command it keeps nothing but the text that was made of it, so what was called and
//! what was said to it is kept here, on this computer, from when its message is in the chat. A message nobody can say
//! that of for sure is shown as the engine has it.

use codepuppy_contracts::entities::{MessageId, SessionId};
use codepuppy_contracts::ports::TimestampedIdMint;
use serde::{Deserialize, Serialize};

use crate::composer::{MadeKind, slash_call};
use crate::timeline::{PartContent, SaidAs, TimelineMessage};
use crate::{CommandSent, Snapshot};

/// How many calls are kept of one chat and of all of them, as the released client does. The oldest go first.
const IN_A_CHAT: usize = 16;
const IN_ALL: usize = 64;
/// The most characters that are kept of what was said to a command.
const LONGEST: usize = 4_000;

/// What a name after a `/` was the name of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CalledOf {
    Command,
    Skill,
    /// A prompt a connector has for the user.
    Connector,
}

/// What a message called instead of saying it all itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Called<'a> {
    pub of: CalledOf,
    pub name: &'a str,
    /// What was said to it, which may be nothing.
    pub said: &'a str,
    /// Whether that is all that was said.
    pub is_whole: bool,
}

impl Called<'_> {
    /// What the user wrote to call it. `None` when not all of it is known.
    pub fn written(&self) -> Option<String> {
        let said = if self.said.is_empty() { String::new() } else { format!(" {}", self.said) };
        self.is_whole.then(|| format!("/{}{said}", self.name))
    }
}

/// A call of a command, for as long as it is kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeptCall {
    pub(crate) chat: SessionId,
    /// The message the engine made of it.
    message: MessageId,
    /// The message it went out as.
    sent: MessageId,
    of: CalledOf,
    name: String,
    said: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_cut: bool,
}

/// `calls` without those there is no room for.
fn within_bounds(calls: &mut Vec<KeptCall>) {
    let mut is_kept: Vec<bool> = Vec::with_capacity(calls.len());
    for (index, call) in calls.iter().enumerate() {
        let later = calls.iter().skip(index + 1);
        is_kept.push(later.filter(|later| later.chat == call.chat).count() < IN_A_CHAT);
    }
    let mut is_kept = is_kept.into_iter();
    calls.retain(|_| is_kept.next().unwrap_or_default());
    calls.drain(..calls.len().saturating_sub(IN_ALL));
}

/// The calls an earlier run kept, and since then those of this one.
pub(crate) fn go_on_with(earlier: Vec<KeptCall>, calls: &mut Vec<KeptCall>) {
    let is_known = |of: &KeptCall| calls.iter().any(|call| call.message == of.message);
    let mut all: Vec<_> = earlier.into_iter().filter(|of| !is_known(of)).collect();
    all.append(calls);
    within_bounds(&mut all);
    *calls = all;
}

impl Snapshot {
    /// What `message` called, if it is known to have called something.
    pub fn called<'a>(&'a self, message: &'a TimelineMessage) -> Option<Called<'a>> {
        if let SaidAs::Skill(name) = &message.facts.said_as {
            let said = message.parts.iter().find_map(|part| match &part.content {
                PartContent::Text(text) => Some(crate::comments::said(&text.text).0),
                _ => None,
            });
            return Some(Called { of: CalledOf::Skill, name, said: said.unwrap_or_default(), is_whole: true });
        }
        let kept = self.unsent.called.iter().find(|kept| kept.message == message.id)?;
        Some(Called { of: kept.of, name: &kept.name, said: &kept.said, is_whole: !kept.is_cut })
    }

    /// Something came to `session`, or it is known now that a command went there: keeps what was called for each message
    /// there that a command made. That is the first one that came since the command and that no later one can have made.
    pub(crate) fn finds_what_was_called(&mut self, session: &SessionId) {
        let calls = &self.unsent.called;
        let went = self.commands.iter().filter(|(_, of)| &of.chat == session && of.may_run);
        let of_chat = || calls.iter().filter(|call| &call.chat == session);
        let is_full = of_chat().count() >= IN_A_CHAT;
        // One there was no room for is not looked for again.
        let is_let_go = |of: &CommandSent| {
            let mut kept = of_chat().filter_map(|call| self.commands.get(&call.sent));
            is_full && kept.any(|later| later.pressed > of.pressed)
        };
        let is_looked_for =
            |id: &MessageId, of: &CommandSent| !calls.iter().any(|call| call.sent == *id) && !is_let_go(of);
        let has_open = went.clone().any(|(id, of)| of.said.is_some() && is_looked_for(id, of));
        let Some(chat) = self.timelines.get(session).filter(|_| has_open) else { return };
        let came = went.map(|(id, of)| (id, of, of.sent.came_since(MadeKind::Said, chat.said_from_the_last()).ids));
        let came: Vec<_> = came.collect();
        let can_be = |message: &MessageId| {
            // Ours go by the ids they were given here, and what the engine says itself nobody called.
            !TimestampedIdMint::is_formed_here(message.as_str())
                && !calls.iter().any(|call| call.message == *message)
                && chat.message(message).is_some_and(|message| message.facts.said_as == SaidAs::Words)
        };
        let mut found = Vec::new();
        for (id, of, ids) in came.iter().filter(|(id, of, _)| is_looked_for(id, of)) {
            let Some(said) = of.said.as_ref().map(|said| &said.submission.text) else { continue };
            let is_of_a_later = |message: &str| {
                let mut later = came.iter().filter(|(_, other, _)| other.pressed > of.pressed);
                later.any(|(.., ids)| ids.iter().any(|(id, _)| *id == message))
            };
            let its = ids.iter().rev().filter(|(message, is_its)| *is_its && !is_of_a_later(message));
            let its = its.filter_map(|(message, _)| MessageId::new(*message).ok()).find(can_be);
            let (Some(message), Some((name, said))) = (its, slash_call(said)) else { continue };
            let is_cut = said.chars().nth(LONGEST).is_some();
            found.push(KeptCall {
                chat: session.clone(),
                message,
                sent: (*id).clone(),
                of: if of.sent.by_connector { CalledOf::Connector } else { CalledOf::Command },
                name: name.to_owned(),
                said: said.chars().take(LONGEST).collect(),
                is_cut,
            });
        }
        self.unsent.called.append(&mut found);
        within_bounds(&mut self.unsent.called);
    }
}
