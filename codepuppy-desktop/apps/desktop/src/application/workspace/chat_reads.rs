//! What the engine says about a chat when it is asked, for as long as a window shows it. It is asked when
//! the page is opened and once more after every step of a turn; what it said last stays meanwhile.

use codepuppy_contracts::entities::MessageId;

use super::*;
use crate::application::engine_events::Wanted;
use crate::composition::engine::LazyEngine;

/// What was read of the chats that windows show, by their session.
pub(super) struct ChatReads<T>(BTreeMap<SessionId, ChatRead<T>>);

struct ChatRead<T> {
    found: ChatFound<T>,
    /// How far the chat was when it was asked for last.
    asked: Option<ChatMark>,
    is_on_its_way: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ChatFound<T> {
    Reading,
    Failed,
    Is(T),
}

/// How far a chat is. It is asked for again once this is another one: with the next prompt, after a step
/// and at the end of the turn.
#[derive(Clone, PartialEq, Eq)]
struct ChatMark {
    generation: EngineGeneration,
    messages: usize,
    last: Option<MessageId>,
    is_running: bool,
}

/// One thing that is read of a chat.
pub(super) struct ChatReader<T> {
    pub kept: fn(&mut WorkspaceScope) -> &mut ChatReads<T>,
    /// What an engine is started for when the user waits for it.
    pub subject: &'static str,
    pub wanted: fn(SessionId) -> Wanted,
}

impl<T> Default for ChatReads<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T> Default for ChatRead<T> {
    fn default() -> Self {
        Self { found: ChatFound::Reading, asked: None, is_on_its_way: false }
    }
}

impl<T: PartialEq> ChatReads<T> {
    pub(super) fn of(&self, session: &SessionId) -> Option<&ChatFound<T>> {
        self.0.get(session).map(|read| &read.found)
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    /// Forgets the chats no window is in any more.
    pub(super) fn keep(&mut self, chats: &BTreeSet<SessionId>) {
        self.0.retain(|session, read| read.is_on_its_way || chats.contains(session));
    }

    /// Reads `session` anew, as if it was never read.
    pub(super) fn start_over(&mut self, session: &SessionId) {
        self.0.remove(session);
    }

    /// Reads `session` once more. What is known of it holds until then.
    pub(super) fn look_again(&mut self, session: &SessionId) {
        if let Some(read) = self.0.get_mut(session) {
            read.asked = None;
        }
    }

    /// A read of `session` ended; `None` when its engine is gone.
    fn ended(&mut self, session: SessionId, found: Option<ChatFound<T>>) {
        let read = self.0.entry(session).or_default();
        read.is_on_its_way = false;
        match found {
            // The same one stays as it is drawn.
            Some(found) if found != read.found => read.found = found,
            Some(_) => {}
            // What the engine said before still holds.
            None if read.found == ChatFound::Reading => read.found = ChatFound::Failed,
            None => {}
        }
    }

    /// The engine that was started to be asked about `session` runs, or does not.
    pub(super) fn engine_started(&mut self, session: SessionId, runs: bool) {
        if !runs {
            return self.ended(session, None);
        }
        if let Some(read) = self.0.get_mut(&session) {
            read.is_on_its_way = false;
        }
    }
}

impl HostCore {
    /// Has `read` ask the engine about `session` for `window`, unless nothing happened there since it was
    /// asked last. `is_awaited`: the user waits for it, so an engine is started if none runs.
    pub(super) fn read_chat<T: PartialEq + Send + 'static>(
        &mut self,
        reader: &ChatReader<T>,
        window: WindowId,
        session: SessionId,
        is_awaited: bool,
        read: impl FnOnce(&LazyEngine, &SessionId, EngineGeneration) -> Option<ChatFound<T>> + Send + 'static,
    ) {
        let mark = self.chat_mark(&session);
        let engine = self.server.engine().cloned();
        let kept = reader.kept;
        let known = kept(&mut self.workspace).0.entry(session.clone()).or_default();
        if known.is_on_its_way || known.asked.as_ref() == Some(&mark) {
            return;
        }
        let Some(engine) = engine else {
            known.asked = Some(mark);
            known.found = ChatFound::Failed;
            return self.kernel.redraw();
        };
        let submitted = if engine.running_generation() == Some(mark.generation) {
            let (asked, unread, generation) = (session.clone(), session.clone(), mark.generation);
            let read = move || -> Settle<WorkspaceScope> {
                let found = read(&engine, &asked, generation);
                Box::new(move |own, standing, _| {
                    if standing.is_current() {
                        kept(own).ended(asked, found);
                    } else {
                        kept(own).start_over(&asked);
                    }
                    None
                })
            };
            let read = Job::on(LaneName::Files, read).lost_untold();
            self.submit(read.if_lost(move |own, _, _| kept(own).ended(unread, None))).map(|()| Some(mark)).map_err(drop)
        } else if is_awaited && known.found == ChatFound::Reading {
            // Nothing was read yet, and the user waits for it.
            let (owner, wanted) = (LeaseOwner::Window { id: window }, (reader.wanted)(session.clone()));
            self.start_engine_for(window, owner, reader.subject, wanted).map(|()| None).map_err(drop)
        } else {
            return;
        };
        // A lane that is full is asked again with the next poll.
        if let (Ok(asked), Some(known)) = (submitted, kept(&mut self.workspace).0.get_mut(&session)) {
            known.is_on_its_way = true;
            known.asked = asked;
        }
    }

    fn chat_mark(&self, session: &SessionId) -> ChatMark {
        use codepuppy_session::ExecutionStatus::{Running, Stopping};
        let timeline = self.conversation.snapshot().timeline(session);
        let messages = timeline.map(|timeline| timeline.messages()).unwrap_or_default();
        ChatMark {
            generation: self.server.generation(),
            messages: messages.len(),
            last: messages.last().map(|message| message.id.clone()),
            is_running: timeline.is_some_and(|timeline| matches!(timeline.status(), Running { .. } | Stopping)),
        }
    }

    /// Reads what the workspace pages on screen show of their chats and that has gone on since.
    pub(super) fn poll_chat_reads(&mut self) {
        let chats = self.windows.values().filter_map(|state| state.chat.as_ref()?.session.clone());
        let chats: BTreeSet<SessionId> = chats.collect();
        self.workspace.reviews.keep(&chats);
        self.workspace.produced.keep(&chats);
        for window in self.windows.ids() {
            let Some(state) = self.windows.get(&window) else { continue };
            let view = &state.parts.workspace().view;
            let (reviewed, files) = (view.review_shown, view.files_shown);
            let Some(chat) = state.chat.clone().filter(|_| state.shows(Surface::Workspace)) else {
                continue;
            };
            let (Some(session), Some(page)) = (chat.session, self.rail_page(window)) else { continue };
            // How many files it changed stands on the tab whatever page is seen. That alone is not worth the
            // start of an engine.
            let is_read = page == WorkspaceTab::Review && reviewed == ReviewShown::Turn;
            self.review_turn(window, session.clone(), chat.directory.clone(), is_read);
            if page == WorkspaceTab::Files && files == FilesShown::Produced {
                self.read_produced(window, session, chat.directory);
            }
        }
    }
}
