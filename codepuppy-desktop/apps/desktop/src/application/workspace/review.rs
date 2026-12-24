//! What the last turn of a chat changed. The engine compared the files before and after it and says so
//! when it is asked; that happens while a window shows it, once more after every step of the turn. How far
//! a window has opened it is its own.

use std::cell::RefCell;

use codepuppy_contracts::entities::MessageId;
use codepuppy_ui::list_item_key;
use codepuppy_workspace::{REVIEW_SPLIT_WIDTH, ReviewFile, ReviewView, block_row};
use feature_workspace::{TURN_KEY, TurnAction, TurnChangesView, TurnState};

use super::*;
use crate::application::engine_events::Wanted;
use crate::bindings::review as review_binding;
use crate::shell::SystemAsk;

/// The changes of the chats that windows show, by their session.
#[derive(Default)]
pub(super) struct TurnReviews(BTreeMap<SessionId, TurnReview>);

#[derive(Default)]
struct TurnReview {
    found: TurnFound,
    /// How far the chat was when they were asked for last.
    asked: Option<TurnMark>,
    is_on_its_way: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
enum TurnFound {
    #[default]
    Reading,
    NoRepository,
    Failed,
    Files(Arc<[ReviewFile]>),
}

/// How far a chat is. Its changes are asked for again once this is another one: with the next prompt, after
/// a step and at the end of the turn.
#[derive(Clone, PartialEq, Eq)]
struct TurnMark {
    generation: EngineGeneration,
    messages: usize,
    last: Option<MessageId>,
    is_running: bool,
}

/// How a window reads the changes of the chat it is in.
#[derive(Default)]
pub(super) struct ReviewPart {
    /// The chat `view` is of; another one starts anew.
    session: Option<SessionId>,
    view: ReviewView,
    /// The room the rows had last.
    width: Option<u32>,
    composed: RefCell<Option<Composed>>,
}

/// The rows a window drew, and what they were made of.
struct Composed {
    files: Arc<[ReviewFile]>,
    view: ReviewView,
    has_room: bool,
    locale: Locale,
    shown: TurnChangesView,
}

impl ReviewPart {
    /// Forgets how far it was, but not the layout.
    pub(super) fn forget(&mut self) {
        *self = Self { width: self.width, ..Self::default() };
    }

    /// How the window reads `session`.
    fn view_of(&self, session: &SessionId) -> ReviewView {
        if self.session.as_ref() == Some(session) { self.view.clone() } else { ReviewView::default() }
    }

    fn has_room(&self) -> bool {
        self.width.is_none_or(|width| width >= REVIEW_SPLIT_WIDTH)
    }

    /// The rows of `files`. They are made once for as long as nothing about them changes.
    fn compose(&self, session: &SessionId, files: &Arc<[ReviewFile]>, locale: Locale) -> TurnChangesView {
        let (view, has_room) = (self.view_of(session), self.has_room());
        let mut composed = self.composed.borrow_mut();
        let known = composed.as_ref().filter(|known| {
            Arc::ptr_eq(&known.files, files)
                && known.view == view
                && known.has_room == has_room
                && known.locale == locale
        });
        if let Some(known) = known {
            return known.shown.clone();
        }
        let shown = review_binding::changes(files, &view, has_room, &codepuppy_ui::I18nCatalog::new(locale));
        *composed = Some(Composed { files: Arc::clone(files), view, has_room, locale, shown: shown.clone() });
        shown
    }
}

impl TurnReviews {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    /// A read of the changes of `session` ended.
    fn read(&mut self, session: SessionId, found: Option<TurnFound>) {
        let review = self.0.entry(session).or_default();
        review.is_on_its_way = false;
        match found {
            // The same ones stay as they are drawn.
            Some(found) if found != review.found => review.found = found,
            Some(_) => {}
            // The engine is gone. What it said before still holds.
            None if review.found == TurnFound::Reading => review.found = TurnFound::Failed,
            None => {}
        }
    }
}

impl HostCore {
    /// What `window` shows of the last turn of its chat. A chat without a turn changed nothing.
    pub(super) fn turn_state(&self, state: &WindowState) -> TurnState {
        let Some(session) = state.chat.as_ref().and_then(|chat| chat.session.as_ref()) else {
            return TurnState::Clean;
        };
        match self.workspace.reviews.0.get(session).map(|review| &review.found) {
            None | Some(TurnFound::Reading) => TurnState::Reading,
            Some(TurnFound::NoRepository) => TurnState::NoRepository,
            Some(TurnFound::Failed) => TurnState::Failed,
            Some(TurnFound::Files(files)) if files.is_empty() => TurnState::Clean,
            Some(TurnFound::Files(files)) => {
                TurnState::Changed(state.parts.workspace().review.compose(session, files, state.summary.locale))
            }
        }
    }

    /// Names in `files`, which `window` lists, what the last turn of its chat did to them.
    pub(super) fn mark_changed(&self, state: &WindowState, files: &mut [feature_workspace::FileTreeItemView]) {
        let session = state.chat.as_ref().and_then(|chat| chat.session.as_ref());
        let review = session.and_then(|session| self.workspace.reviews.0.get(session));
        let Some(TurnFound::Files(changed)) = review.map(|review| &review.found) else { return };
        let catalog = codepuppy_ui::I18nCatalog::new(state.summary.locale);
        let kinds: BTreeMap<&str, _> =
            changed.iter().filter(|file| !file.outside).map(|file| (file.path.as_str(), file.kind)).collect();
        for file in files {
            let kind = kinds.get(file.path.as_str()).map(|kind| catalog.text(review_binding::kind_message(*kind)));
            file.change = kind.map(str::to_owned);
        }
    }

    /// Asks for the changes of every chat whose window shows them now, or marks its files with them, and
    /// that has gone on since.
    pub(super) fn poll_reviews(&mut self) {
        let chats = self.windows.values().filter_map(|state| state.chat.as_ref()?.session.clone());
        let chats: BTreeSet<SessionId> = chats.collect();
        self.workspace.reviews.0.retain(|session, review| review.is_on_its_way || chats.contains(session));
        for window in self.windows.ids() {
            let Some(state) = self.windows.get(&window) else { continue };
            let tab = state.parts.workspace().view.tab;
            let is_shown = state.summary.surface == Surface::Workspace && tab != WorkspaceTab::Changes;
            let Some(chat) = state.chat.clone().filter(|_| is_shown) else { continue };
            if let Some(session) = chat.session {
                // A mark in the list of files is not worth the start of an engine.
                self.review_turn(window, session, chat.directory, tab == WorkspaceTab::Turn);
            }
        }
    }

    fn review_turn(&mut self, window: WindowId, session: SessionId, directory: CanonicalDirectory, is_awaited: bool) {
        let mark = self.turn_mark(&session);
        let engine = self.server.engine().cloned();
        let review = self.workspace.reviews.0.entry(session.clone()).or_default();
        if review.is_on_its_way || review.asked.as_ref() == Some(&mark) {
            return;
        }
        let Some(engine) = engine else {
            review.asked = Some(mark);
            review.found = TurnFound::Failed;
            return self.kernel.redraw();
        };
        let submitted = if engine.running_generation() == Some(mark.generation) {
            let disk = self.workspace.disk.clone();
            let (asked, unread, generation) = (session.clone(), session.clone(), mark.generation);
            let read = move || -> Settle<WorkspaceScope> {
                let changed = engine.turn_changes(&asked, generation);
                let found = changed.map(|changed| match changed.map(|changed| disk.review(&directory, changed)) {
                    Ok(Ok(Some(files))) => TurnFound::Files(files.into()),
                    Ok(Ok(None)) => TurnFound::NoRepository,
                    Ok(Err(_)) | Err(_) => TurnFound::Failed,
                });
                Box::new(move |own, standing, _| {
                    if standing.is_current() {
                        own.reviews.read(asked, found);
                    } else {
                        own.reviews.0.remove(&asked);
                    }
                    None
                })
            };
            let read = Job::on(LaneName::Files, read).lost_untold();
            self.submit(read.if_lost(move |own, _, _| own.reviews.read(unread, None)))
                .map(|()| Some(mark))
                .map_err(drop)
        } else if is_awaited && review.found == TurnFound::Reading {
            // Nothing was read yet, and the user waits for it.
            let (owner, wanted) = (LeaseOwner::Window { id: window }, Wanted::Changes(session.clone()));
            self.start_engine_for(window, owner, "conversation.changes", wanted).map(|()| None).map_err(drop)
        } else {
            return;
        };
        // A lane that is full is asked again with the next poll.
        if let (Ok(asked), Some(review)) = (submitted, self.workspace.reviews.0.get_mut(&session)) {
            review.is_on_its_way = true;
            review.asked = asked;
        }
    }

    fn turn_mark(&self, session: &SessionId) -> TurnMark {
        use codepuppy_session::ExecutionStatus::{Running, Stopping};
        let timeline = self.conversation.snapshot().timeline(session);
        let messages = timeline.map(|timeline| timeline.messages()).unwrap_or_default();
        TurnMark {
            generation: self.server.generation(),
            messages: messages.len(),
            last: messages.last().map(|message| message.id.clone()),
            is_running: timeline.is_some_and(|timeline| matches!(timeline.status(), Running { .. } | Stopping)),
        }
    }

    /// The engine that was started to say what `session` changed runs, or does not.
    pub(in crate::application) fn reviews_start(&mut self, session: SessionId, runs: bool) {
        if !runs {
            return self.workspace.reviews.read(session, None);
        }
        if let Some(review) = self.workspace.reviews.0.get_mut(&session) {
            review.is_on_its_way = false;
        }
    }

    pub(super) fn act_on_review(&mut self, window: WindowId, action: TurnAction) -> Result<(), HostError> {
        let Some(session) = self.chat_of(window)?.session else { return Ok(()) };
        if action == TurnAction::Read {
            self.workspace.reviews.0.remove(&session);
            return Ok(());
        }
        let Some(TurnFound::Files(files)) = self.workspace.reviews.0.get(&session).map(|review| review.found.clone())
        else {
            return Ok(());
        };
        let place = |path: &str| files.iter().position(|file| file.path == path);
        let mut own = self.own::<WorkspaceScope>();
        let review = &mut own.window(window).ok_or(HostError::UnknownWindow)?.review;
        review.view = review.view_of(&session);
        review.session = Some(session);
        let view = &mut review.view;
        match action {
            TurnAction::Read => {}
            TurnAction::Split(split) => view.split = split,
            TurnAction::ToggleAll => view.toggle_all(&files),
            TurnAction::ToggleFile { path } => {
                if let Some(at) = place(&path) {
                    view.toggle(&files[at]);
                }
            }
            TurnAction::Unfold { path, segment } => {
                if let Some(at) = place(&path) {
                    view.unfold(&files[at], segment);
                }
            }
            TurnAction::ShowFile { path } => {
                let Some(at) = place(&path) else { return Ok(()) };
                view.open(&files[at]);
                let rows = review.view.rows(&files, review.has_room());
                let row = rows.iter().position(|row| row.file == at);
                own.view(window)?.tab = WorkspaceTab::Turn;
                if let Some(row) = row {
                    self.windows.ask_system(window, SystemAsk::Reveal(list_item_key(TURN_KEY, row)));
                }
            }
            TurnAction::GoOn { path, onwards } => {
                let Some(at) = place(&path) else { return Ok(()) };
                view.go(&files[at], onwards);
                let block = view.block(&files[at]);
                let row = block_row(&files, &review.view.rows(&files, review.has_room()), at, block);
                if let Some(row) = row {
                    self.windows.ask_system(window, SystemAsk::Reveal(list_item_key(TURN_KEY, row)));
                }
            }
        }
        Ok(())
    }
}

impl DesktopHost {
    /// The rows of the changes in `window` are `width` wide now.
    pub(crate) fn place_changes(&self, window: WindowId, width: u32) {
        let mut core = self.core.borrow_mut();
        let mut own = core.own::<WorkspaceScope>();
        let Some(review) = own.window(window).map(|part| &mut part.review) else { return };
        let had_room = review.has_room();
        review.width = Some(width);
        if review.has_room() != had_room {
            core.kernel.redraw();
        }
    }
}
