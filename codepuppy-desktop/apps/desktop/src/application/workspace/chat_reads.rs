//! Has the engine asked about the chats that windows show. When it is asked, and what its answer means, is of
//! [`ChatReads`].

use codepuppy_workspace::{ChatEngine, ChatFound, ChatMark, ChatReads, ReadStep};

use super::*;
use crate::application::engine_events::Wanted;
use crate::composition::engine::LazyEngine;

/// One thing that is read of a chat.
pub(super) struct ChatReader<T> {
    pub kept: fn(&mut WorkspaceScope) -> &mut ChatReads<T>,
    /// What an engine is started for when the user waits for it.
    pub subject: &'static str,
    pub wanted: fn(SessionId) -> Wanted,
}

/// The job that has `read` say what is `kept` of `session`. The windows that are in it are drawn for that, and
/// no other one.
fn chat_read<T: PartialEq + Send + 'static>(
    kept: fn(&mut WorkspaceScope) -> &mut ChatReads<T>,
    session: SessionId,
    read: impl FnOnce(&SessionId) -> Option<ChatFound<T>> + Send + 'static,
) -> Job<WorkspaceScope> {
    // Whoever answers for it now is asked anew once the one that was to be asked has gone.
    let end = move |own: &mut Own<'_, WorkspaceScope>, is_there: bool, session: &SessionId, found| {
        if !is_there {
            kept(own).start_over(session);
        } else if !kept(own).ended(session, found) {
            return;
        }
        own.redraw_chat(session);
    };
    let (unread, unasked) = (session.clone(), session.clone());
    let read = move || -> Settle<WorkspaceScope> {
        let found = read(&session);
        Box::new(move |own, standing, _| {
            end(own, standing.is_current(), &session, found);
            None
        })
    };
    let read = Job::on(LaneName::Files, read).lost_untold().draws_what_it_says();
    let read = read.if_lost(move |own, standing, _| end(own, standing.is_current(), &unread, None));
    read.if_not_begun(move |own, _, _| end(own, false, &unasked, None))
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
        let (mark, kept) = (self.chat_mark(&session), reader.kept);
        let engine = self.server.engine().cloned();
        let state = match engine.as_ref().map(|engine| engine.running_generation()) {
            None => ChatEngine::Missing,
            Some(runs) if runs == Some(mark.generation) => ChatEngine::Runs,
            Some(_) => ChatEngine::Rests,
        };
        let step = kept(&mut self.workspace).next(&session, &mark, state, is_awaited);
        let is_begun = match (step, engine) {
            (ReadStep::Ask, Some(engine)) => {
                let generation = mark.generation;
                let read = chat_read(kept, session.clone(), move |session| read(&engine, session, generation));
                self.submit(read).is_ok()
            }
            (ReadStep::Start, _) => {
                let (owner, wanted) = (LeaseOwner::Window { id: window }, (reader.wanted)(session.clone()));
                self.start_engine_for(window, owner, reader.subject, wanted).is_ok()
            }
            (ReadStep::Say, _) => return self.windows.redraw_chat(&session),
            _ => return,
        };
        if is_begun {
            kept(&mut self.workspace).begun(&session, step, mark);
        }
    }

    fn chat_mark(&self, session: &SessionId) -> ChatMark {
        let timeline = self.conversation.snapshot().timeline(session);
        let (messages, last) = timeline.map(|timeline| timeline.extent()).unwrap_or_default();
        ChatMark {
            generation: self.server.generation(),
            messages,
            last: last.cloned(),
            is_running: timeline.is_some_and(|timeline| timeline.is_at_work()),
        }
    }

    /// Reads what the workspace pages on screen show of their chats and that has gone on since. The changes of a
    /// chat are read also while the rail is closed: once a turn is over its files stand under the answer, and a message
    /// with comments on them says which of these are about an older turn.
    pub(super) fn poll_chat_reads(&mut self) {
        let chats = self.windows.values().filter_map(|state| state.chat.as_ref()?.session.clone());
        let chats: BTreeSet<SessionId> = chats.collect();
        self.workspace.reviews.keep(&chats);
        let projects = self.windows.values().filter_map(|state| Some(state.chat.as_ref()?.directory.clone()));
        let projects = projects.collect();
        self.workspace.produced.keep(&chats, &projects);
        self.own::<WorkspaceScope>().hear_of_turns(&chats);
        for window in self.windows.ids() {
            let Some(state) = self.windows.get(&window) else { continue };
            let view = &state.parts.workspace().view;
            let (reviewed, files) = (view.review_shown, view.files_shown);
            let page = self.rail_page(window);
            let has_comments =
                || self.draft_key(window).is_some_and(|key| !self.conversation.snapshot().comments_of(&key).is_empty());
            let Some(chat) = state.chat.clone() else { continue };
            let is_of_made = page == Some(WorkspaceTab::Files) && files == FilesShown::Produced;
            let is_over = |session: &SessionId| {
                let timeline = self.conversation.snapshot().timeline(session);
                state.shows(Surface::Conversation) && !timeline.is_some_and(|chat| chat.is_at_work())
            };
            let is_seen = page.is_some() || has_comments() || chat.session.as_ref().is_some_and(is_over);
            let shown = state.presented.as_ref().and_then(|drawn| drawn.page.as_ref()?.conversation());
            if is_of_made || shown.is_some_and(feature_conversation::ViewProps::has_files_of_tasks) {
                self.read_project(&chat.directory);
            }
            let Some(session) = chat.session.filter(|_| is_seen) else { continue };
            // How many files it changed stands on the tab whatever page is seen. That alone is not worth the
            // start of an engine.
            let is_read = page == Some(WorkspaceTab::Review) && reviewed == ReviewShown::Turn;
            self.review_turn(window, session.clone(), chat.directory.clone(), is_read);
            if is_of_made {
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
            let mut core = host.core.borrow_mut();
            let mark = core.chat_mark(&session("ses_1"));
            core.submit(read).unwrap();
            core.workspace.reviews.begun(&session("ses_1"), ReadStep::Ask, mark);
            drop(core);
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

        // The account it is asked for goes first: that is no word on the chat, which whoever is there then is asked for.
        let release = host.core.borrow_mut().hold_lane(LaneName::Files);
        let read = chat_read(|own| &mut own.reviews, session("ses_1"), |_| Some(ChatFound::Is(None)));
        host.core.borrow_mut().submit(read).unwrap();
        host.account_service().unwrap().forget_all_credentials();
        drop(release);
        host.flush_background();
        assert_ne!(host.core.borrow().workspace.reviews.of(&session("ses_1")), Some(&ChatFound::Failed));
    }
}
