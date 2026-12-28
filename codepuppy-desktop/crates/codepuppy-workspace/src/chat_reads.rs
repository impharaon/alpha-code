//! What the engine says about a chat when it is asked, for as long as a window shows it. It is asked when
//! the page is opened and once more after every step of a turn; what it said last stays meanwhile. It is no answer
//! for what happened since: when nobody can be asked about that, the chat could not be read.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{EngineGeneration, MessageId, SessionId};

/// What was read of the chats that windows show, by their session.
pub struct ChatReads<T>(BTreeMap<SessionId, ChatRead<T>>);

struct ChatRead<T> {
    found: ChatFound<T>,
    /// How far the chat was for `found`; `None` when that may be older than a change of what it is about.
    is_of: Option<ChatMark>,
    /// How far the chat was when it was asked for last.
    asked: Option<ChatMark>,
    is_on_its_way: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatFound<T> {
    Reading,
    Failed,
    Is(T),
}

/// How far a chat is. It is asked for again once this is another one: with the next prompt, after a step
/// and at the end of the turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMark {
    pub generation: EngineGeneration,
    pub messages: usize,
    pub last: Option<MessageId>,
    pub is_running: bool,
}

impl ChatMark {
    /// Whether nothing happened in the chat between the two, whichever engine tells of it.
    fn is_as_far_as(&self, other: &ChatMark) -> bool {
        (self.messages, &self.last, self.is_running) == (other.messages, &other.last, other.is_running)
    }
}

/// The engine that answers for a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatEngine {
    Runs,
    /// It does not run now, and can be started.
    Rests,
    Missing,
}

/// What is to be done to have a chat read. Only what a lane took is [begun](ChatReads::begun); anything else is asked
/// for with the next look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStep {
    Nothing,
    /// The engine is asked.
    Ask,
    /// It is started before it can be asked.
    Start,
    /// There is none to ask, which the windows of the chat say.
    Say,
}

impl<T> Default for ChatReads<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T> Default for ChatRead<T> {
    fn default() -> Self {
        Self { found: ChatFound::Reading, is_of: None, asked: None, is_on_its_way: false }
    }
}

impl<T> ChatRead<T> {
    /// Whether what was found is what a chat at `mark` is asked for.
    fn is_known_at(&self, mark: Option<&ChatMark>) -> bool {
        let is_so_far = self.is_of.as_ref().zip(mark).is_some_and(|(of, mark)| of.is_as_far_as(mark));
        matches!(self.found, ChatFound::Is(_)) && is_so_far
    }
}

impl<T> ChatReads<Option<T>> {
    /// What is known of `session`; none as well where there is nothing to know, or it could not be read.
    pub fn known(&self, session: &SessionId) -> Option<&T> {
        match &self.0.get(session)?.found {
            ChatFound::Is(found) => found.as_ref(),
            _ => None,
        }
    }
}

impl<T: PartialEq> ChatReads<T> {
    pub fn of(&self, session: &SessionId) -> Option<&ChatFound<T>> {
        self.0.get(session).map(|read| &read.found)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Forgets the chats no window is in any more.
    pub fn keep(&mut self, chats: &BTreeSet<SessionId>) {
        self.0.retain(|session, read| read.is_on_its_way || chats.contains(session));
    }

    /// Reads `session` anew, as if it was never read.
    pub fn start_over(&mut self, session: &SessionId) {
        self.0.remove(session);
    }

    /// Something changed. `session` is read once more when what is known of it `concerns` that, and always after a read
    /// that is on its way, which may have come too early. What is known holds until then.
    pub fn look_again(&mut self, session: &SessionId, concerns: impl FnOnce(&T) -> bool) {
        if let Some(read) = self.0.get_mut(session)
            && (read.is_on_its_way || matches!(&read.found, ChatFound::Is(known) if concerns(known)))
        {
            (read.asked, read.is_of) = (None, None);
        }
    }

    /// What `session`, which is at `mark` now, needs to be read: nothing while it is asked for, nor after that before
    /// something happens there. An engine is started only for what the user waits for (`is_awaited`) and is not known
    /// of the chat as it is now, and not again once that failed.
    pub fn next(&mut self, session: &SessionId, mark: &ChatMark, engine: ChatEngine, is_awaited: bool) -> ReadStep {
        let read = self.0.entry(session.clone()).or_default();
        if read.is_on_its_way || read.asked.as_ref() == Some(mark) {
            return ReadStep::Nothing;
        }
        match engine {
            ChatEngine::Runs => ReadStep::Ask,
            ChatEngine::Rests if is_awaited && read.found != ChatFound::Failed && !read.is_known_at(Some(mark)) => {
                ReadStep::Start
            }
            ChatEngine::Rests => ReadStep::Nothing,
            ChatEngine::Missing => {
                (read.asked, read.found) = (Some(mark.clone()), ChatFound::Failed);
                ReadStep::Say
            }
        }
    }

    /// `step` of `session`, which was at `mark` then, is on its way. An engine that is started is asked afterwards.
    pub fn begun(&mut self, session: &SessionId, step: ReadStep, mark: ChatMark) {
        if let Some(read) = self.0.get_mut(session) {
            (read.is_on_its_way, read.asked) = (true, (step == ReadStep::Ask).then_some(mark));
        }
    }

    /// The engine that was started to be asked about `session` runs, or does not.
    pub fn engine_started(&mut self, session: &SessionId, runs: bool) {
        if !runs {
            self.ended(session, None);
        } else if let Some(read) = self.0.get_mut(session) {
            read.is_on_its_way = false;
        }
    }

    /// A read of `session` ended; `None` when nobody answered, be it that the engine is gone or the worker. Whether
    /// that is another answer than before.
    pub fn ended(&mut self, session: &SessionId, found: Option<ChatFound<T>>) -> bool {
        let read = self.0.entry(session.clone()).or_default();
        read.is_on_its_way = false;
        let found = match found {
            Some(found) => found,
            // Nothing happened since the engine said that.
            None if read.is_known_at(read.asked.as_ref()) => return false,
            None => ChatFound::Failed,
        };
        read.is_of.clone_from(&read.asked);
        // The same one stays as it is drawn.
        let is_new = found != read.found;
        if is_new {
            read.found = found;
        }
        is_new
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn session(id: &str) -> SessionId {
        SessionId::new(id).unwrap()
    }

    fn after(messages: usize) -> ChatMark {
        ChatMark { generation: EngineGeneration::new(1), messages, last: None, is_running: false }
    }

    /// Reads `chat` to its end, with `found` as the answer.
    fn read(reads: &mut ChatReads<u8>, chat: &SessionId, mark: ChatMark, found: Option<ChatFound<u8>>) -> bool {
        assert_eq!(reads.next(chat, &mark, ChatEngine::Runs, false), ReadStep::Ask);
        reads.begun(chat, ReadStep::Ask, mark);
        reads.ended(chat, found)
    }

    #[test]
    fn a_chat_is_asked_for_once_until_something_happens_there() {
        let (mut reads, chat) = (ChatReads::default(), session("ses_1"));
        let ask = |reads: &mut ChatReads<u8>, mark| reads.next(&chat, &mark, ChatEngine::Runs, true);
        assert_eq!(ask(&mut reads, after(1)), ReadStep::Ask);
        // No lane took it.
        assert_eq!(ask(&mut reads, after(1)), ReadStep::Ask);
        reads.begun(&chat, ReadStep::Ask, after(1));
        assert_eq!(ask(&mut reads, after(2)), ReadStep::Nothing, "it is on its way");
        assert!(reads.ended(&chat, Some(ChatFound::Is(1))));
        assert_eq!(ask(&mut reads, after(1)), ReadStep::Nothing);
        assert!(!read(&mut reads, &chat, after(2), Some(ChatFound::Is(1))), "it is what it was");
        reads.look_again(&chat, |known| *known != 1);
        assert_eq!(ask(&mut reads, after(2)), ReadStep::Nothing, "it is nothing of this chat");
        reads.look_again(&chat, |known| *known == 1);
        assert_eq!(reads.of(&chat), Some(&ChatFound::Is(1)), "what is known holds until then");
        assert!(read(&mut reads, &chat, after(2), Some(ChatFound::Is(2))));
        reads.start_over(&chat);
        assert_eq!(reads.of(&chat), None);
        assert_eq!(ask(&mut reads, after(2)), ReadStep::Ask);
    }

    #[test]
    fn what_changes_while_a_chat_is_read_has_it_read_once_more() {
        let (mut reads, chat) = (ChatReads::default(), session("ses_1"));
        let ask = |reads: &mut ChatReads<u8>| reads.next(&chat, &after(1), ChatEngine::Runs, true);
        assert_eq!(ask(&mut reads), ReadStep::Ask);
        reads.begun(&chat, ReadStep::Ask, after(1));
        reads.look_again(&chat, |_| false);
        assert_eq!(ask(&mut reads), ReadStep::Nothing, "it is on its way");
        reads.ended(&chat, Some(ChatFound::Is(1)));
        assert_eq!(ask(&mut reads), ReadStep::Ask, "what it says may be older than the change");
        reads.begun(&chat, ReadStep::Ask, after(1));
        reads.ended(&chat, Some(ChatFound::Is(2)));
        assert_eq!(ask(&mut reads), ReadStep::Nothing);
    }

    #[test]
    fn an_engine_is_started_only_for_what_somebody_waits_for() {
        let (mut reads, chat) = (ChatReads::<u8>::default(), session("ses_1"));
        let rests =
            |reads: &mut ChatReads<u8>, mark, is_awaited| reads.next(&chat, &mark, ChatEngine::Rests, is_awaited);
        assert_eq!(rests(&mut reads, after(1), false), ReadStep::Nothing);
        assert_eq!(rests(&mut reads, after(1), true), ReadStep::Start);
        reads.begun(&chat, ReadStep::Start, after(1));
        assert_eq!(rests(&mut reads, after(1), true), ReadStep::Nothing, "it is starting");
        reads.engine_started(&chat, true);
        assert!(read(&mut reads, &chat, after(1), Some(ChatFound::Is(1))), "it is asked at once");
        let later = |messages| ChatMark { generation: EngineGeneration::new(2), ..after(messages) };
        assert_eq!(rests(&mut reads, later(1), true), ReadStep::Nothing, "what it said last is there");
        // The chat went on, and what the engine said last is not what the user waits for.
        assert_eq!(rests(&mut reads, later(2), false), ReadStep::Nothing);
        assert_eq!(rests(&mut reads, later(2), true), ReadStep::Start);
        reads.begun(&chat, ReadStep::Start, later(2));
        reads.engine_started(&chat, false);
        assert_eq!(reads.of(&chat), Some(&ChatFound::Failed));
        assert_eq!(rests(&mut reads, later(2), true), ReadStep::Nothing);

        // One that does not start is not started again and again.
        let other = session("ses_2");
        assert_eq!(reads.next(&other, &after(1), ChatEngine::Rests, true), ReadStep::Start);
        reads.begun(&other, ReadStep::Start, after(1));
        reads.engine_started(&other, false);
        assert_eq!(reads.of(&other), Some(&ChatFound::Failed));
        assert_eq!(reads.next(&other, &after(1), ChatEngine::Rests, true), ReadStep::Nothing);
    }

    #[test]
    fn what_was_read_holds_only_for_as_long_as_nothing_happened_when_nobody_answers() {
        let (mut reads, chat) = (ChatReads::default(), session("ses_1"));
        assert!(read(&mut reads, &chat, after(1), None));
        assert_eq!(reads.of(&chat), Some(&ChatFound::Failed));
        assert!(read(&mut reads, &chat, after(2), Some(ChatFound::Is(1))));
        // Another engine is asked about the same.
        let again = ChatMark { generation: EngineGeneration::new(2), ..after(2) };
        assert!(!read(&mut reads, &chat, again, None));
        assert_eq!(reads.of(&chat), Some(&ChatFound::Is(1)));
        // A turn went by since, or one of the files changed: what was read says nothing of that.
        assert!(read(&mut reads, &chat, after(3), None));
        assert_eq!(reads.of(&chat), Some(&ChatFound::Failed));
        assert!(read(&mut reads, &chat, after(4), Some(ChatFound::Is(1))));
        reads.look_again(&chat, |_| true);
        assert!(read(&mut reads, &chat, after(4), None));
        assert_eq!(reads.of(&chat), Some(&ChatFound::Failed));
        assert_eq!(reads.next(&chat, &after(4), ChatEngine::Runs, true), ReadStep::Nothing, "the user asks again");
        reads.start_over(&chat);
        assert_eq!(reads.next(&chat, &after(4), ChatEngine::Runs, true), ReadStep::Ask);
    }

    #[test]
    fn a_chat_nobody_could_be_asked_about_says_so_once() {
        let mut reads = ChatReads::default();

        let other = session("ses_2");
        let missing = |reads: &mut ChatReads<u8>, mark| reads.next(&other, &mark, ChatEngine::Missing, true);
        assert_eq!(missing(&mut reads, after(1)), ReadStep::Say);
        assert_eq!(missing(&mut reads, after(1)), ReadStep::Nothing);
        assert_eq!(reads.of(&other), Some(&ChatFound::Failed));
    }

    #[test]
    fn a_chat_no_window_is_in_is_forgotten_once_its_read_ended() {
        let (mut reads, chat, other) = (ChatReads::default(), session("ses_1"), session("ses_2"));
        read(&mut reads, &other, after(1), Some(ChatFound::Is(1)));
        assert_eq!(reads.next(&chat, &after(1), ChatEngine::Runs, false), ReadStep::Ask);
        reads.begun(&chat, ReadStep::Ask, after(1));
        reads.keep(&BTreeSet::new());
        assert_eq!((reads.of(&chat), reads.of(&other)), (Some(&ChatFound::Reading), None));
        reads.ended(&chat, Some(ChatFound::Is(1)));
        reads.keep(&BTreeSet::new());
        assert_eq!(reads.of(&chat), None);
    }
}
