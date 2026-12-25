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

    /// A read of `session` ended; `None` when its engine is gone. Whether that is another answer than before.
    fn ended(&mut self, session: SessionId, found: Option<ChatFound<T>>) -> bool {
        let read = self.0.entry(session).or_default();
        read.is_on_its_way = false;
        let found = match found {
            Some(found) => found,
            // What the engine said before still holds.
            None if read.found == ChatFound::Reading => ChatFound::Failed,
            None => return false,
        };
        // The same one stays as it is drawn.
        let is_new = found != read.found;
        if is_new {
            read.found = found;
        }
        is_new
    }

    /// The engine that was started to be asked about `session` runs, or does not.
    pub(super) fn engine_started(&mut self, session: SessionId, runs: bool) {
        if !runs {
            self.ended(session, None);
            return;
        }
        if let Some(read) = self.0.get_mut(&session) {
            read.is_on_its_way = false;
        }
    }
}

/// The job that has `read` say what is `kept` of `session`. The windows that are in it are drawn for that, and
/// no other one.
fn chat_read<T: PartialEq + Send + 'static>(
    kept: fn(&mut WorkspaceScope) -> &mut ChatReads<T>,
    session: SessionId,
    read: impl FnOnce(&SessionId) -> Option<ChatFound<T>> + Send + 'static,
) -> Job<WorkspaceScope> {
    let unread = session.clone();
    let read = move || -> Settle<WorkspaceScope> {
        let found = read(&session);
        Box::new(move |own, standing, _| {
            let is_new = if standing.is_current() {
                kept(own).ended(session.clone(), found)
            } else {
                kept(own).start_over(&session);
                true
            };
            if is_new {
                own.redraw_chat(&session);
            }
            None
        })
    };
    let lost = move |own: &mut Own<'_, WorkspaceScope>, _, _: &mut Effects| {
        if kept(own).ended(unread.clone(), None) {
            own.redraw_chat(&unread);
        }
    };
    Job::on(LaneName::Files, read).lost_untold().if_lost(lost).draws_what_it_says()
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
            return self.windows.redraw_chat(&session);
        };
        let submitted = if engine.running_generation() == Some(mark.generation) {
            let generation = mark.generation;
            let read = chat_read(kept, session.clone(), move |session| read(&engine, session, generation));
            self.submit(read).map(|()| Some(mark)).map_err(drop)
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

    /// Reads what the workspace pages on screen show of their chats and that has gone on since. The changes of a
    /// chat whose next message has comments on them are read also while the rail is closed: the message says
    /// which comments are about an older turn.
    pub(super) fn poll_chat_reads(&mut self) {
        let chats = self.windows.values().filter_map(|state| state.chat.as_ref()?.session.clone());
        let chats: BTreeSet<SessionId> = chats.collect();
        self.workspace.reviews.keep(&chats);
        self.workspace.produced.keep(&chats);
        for window in self.windows.ids() {
            let Some(state) = self.windows.get(&window) else { continue };
            let view = &state.parts.workspace().view;
            let (reviewed, files) = (view.review_shown, view.files_shown);
            let page = self.rail_page(window);
            let has_comments =
                || self.draft_key(window).is_some_and(|key| !self.conversation.snapshot().comments_of(&key).is_empty());
            let Some(chat) = state.chat.clone().filter(|_| page.is_some() || has_comments()) else { continue };
            let Some(session) = chat.session else { continue };
            // How many files it changed stands on the tab whatever page is seen. That alone is not worth the
            // start of an engine.
            let is_read = page == Some(WorkspaceTab::Review) && reviewed == ReviewShown::Turn;
            self.review_turn(window, session.clone(), chat.directory.clone(), is_read);
            if page == Some(WorkspaceTab::Files) && files == FilesShown::Produced {
                self.read_produced(window, session, chat.directory);
            }
        }
        self.follow_jumps();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_ui::host::Env;

    use super::*;

    /// What a chat changed is news of that chat: it is drawn where the chat is, once.
    #[test]
    fn what_was_read_of_a_chat_is_drawn_in_its_windows_alone() {
        let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
        let root = std::env::temp_dir().join(format!("cp-chat-reads-{started}"));
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let config = crate::launch_config(None).unwrap();
        let host = composition.desktop_host(config, crate::HostEnvironment::system(|_| None));
        let session = |id: &str| SessionId::new(id).unwrap();
        let window_on = |id| {
            let folder = std::env::temp_dir().to_string_lossy().trim_end_matches('/').to_owned();
            let window = host.open_window_in(CanonicalDirectory::new(folder).unwrap()).window();
            host.open_chat_session(window, Some(session(id))).unwrap();
            window
        };
        let all = [window_on("ses_1"), window_on("ses_1"), window_on("ses_2")];
        let draw = || all.iter().for_each(|window| drop(host.present(*window, Env::new(false, 1.0), 1280.0)));
        let stale = || all.map(|window| host.is_stale(window));
        for _ in 0..3 {
            host.poll_background();
            host.flush_background();
            draw();
        }
        assert_eq!(stale(), [false; 3]);
        let hears = |found: Option<ChatFound<_>>| {
            let read = chat_read(|own| &mut own.reviews, session("ses_1"), move |_| found);
            host.core.borrow_mut().submit(read).unwrap();
            host.flush_background();
            host.poll_background();
            let seen = stale();
            draw();
            seen
        };
        let shown = [true, true, false];
        assert_eq!(hears(Some(ChatFound::Is(None))), shown);
        assert_eq!(hears(Some(ChatFound::Is(None))), [false; 3], "it is what it was");
        assert_eq!(hears(None), [false; 3], "what the engine said before still holds");
        assert_eq!(hears(Some(ChatFound::Failed)), shown);
    }
}
