//! What the last turn of a chat changed. The engine compared the files before and after it and says so
//! when it is asked; that happens while a window shows it, once more after every step of the turn. How far
//! a window has opened it is its own.

use std::cell::RefCell;

use codepuppy_ui::list_item_key;
use codepuppy_workspace::{REVIEW_SPLIT_WIDTH, ReviewFile, ReviewView, block_row};
use feature_workspace::{TURN_KEY, TurnAction, TurnChangesView, TurnState};

use super::chat_reads::{ChatFound, ChatReader, ChatReads};
use super::*;
use crate::application::engine_events::Wanted;
use crate::bindings::review as review_binding;
use crate::shell::SystemAsk;

/// The changes of the last turn of the chats that windows show; `None` under no version control, where
/// nothing is ever compared.
pub(super) type TurnReviews = ChatReads<Option<Arc<[ReviewFile]>>>;

const CHANGES: ChatReader<Option<Arc<[ReviewFile]>>> =
    ChatReader { kept: |own| &mut own.reviews, subject: "conversation.changes", wanted: Wanted::Changes };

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
    /// One that forgot how far it was, but not the layout.
    pub(super) fn emptied(&self) -> Self {
        Self { width: self.width, ..Self::default() }
    }

    /// As far as `left` was, unless the window opened something of a chat since; the layout is the one of now.
    pub(super) fn take_back(&mut self, left: Self) {
        if self.session.is_none() {
            *self = Self { width: self.width, ..left };
        }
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

impl HostCore {
    /// What `window` shows of the last turn of its chat. A chat without a turn changed nothing.
    pub(super) fn turn_state(&self, state: &WindowState) -> TurnState {
        let Some(session) = state.chat.as_ref().and_then(|chat| chat.session.as_ref()) else {
            return TurnState::Clean;
        };
        match self.workspace.reviews.of(session) {
            None | Some(ChatFound::Reading) => TurnState::Reading,
            Some(ChatFound::Failed) => TurnState::Failed,
            Some(ChatFound::Is(None)) => TurnState::NoRepository,
            Some(ChatFound::Is(Some(files))) if files.is_empty() => TurnState::Clean,
            Some(ChatFound::Is(Some(files))) => {
                TurnState::Changed(state.parts.workspace().review.compose(session, files, state.summary.locale))
            }
        }
    }

    /// Names in `files`, which `window` lists, what the last turn of its chat did to them.
    pub(super) fn mark_changed(&self, state: &WindowState, files: &mut [feature_workspace::FileTreeItemView]) {
        let session = state.chat.as_ref().and_then(|chat| chat.session.as_ref());
        let found = session.and_then(|session| self.workspace.reviews.of(session));
        let Some(ChatFound::Is(Some(changed))) = found else { return };
        let catalog = codepuppy_ui::I18nCatalog::new(state.summary.locale);
        let kinds: BTreeMap<&str, _> =
            changed.iter().filter(|file| !file.outside).map(|file| (file.path.as_str(), file.kind)).collect();
        for file in files {
            let kind = kinds.get(file.path.as_str()).map(|kind| catalog.text(review_binding::kind_message(*kind)));
            file.change = kind.map(str::to_owned);
        }
    }

    pub(super) fn review_turn(
        &mut self,
        window: WindowId,
        session: SessionId,
        directory: CanonicalDirectory,
        is_awaited: bool,
    ) {
        let disk = self.workspace.disk.clone();
        self.read_chat(&CHANGES, window, session, is_awaited, move |engine, session, generation| {
            let changed = engine.turn_changes(session, generation)?;
            Some(match changed.map(|changed| disk.review(&directory, changed)) {
                Ok(Ok(files)) => ChatFound::Is(files.map(Into::into)),
                Ok(Err(_)) | Err(_) => ChatFound::Failed,
            })
        });
    }

    /// The engine that was started to say what `session` changed runs, or does not.
    pub(in crate::application) fn changes_engine_started(&mut self, session: SessionId, runs: bool) {
        self.workspace.reviews.engine_started(session, runs);
    }

    pub(super) fn act_on_review(&mut self, window: WindowId, action: TurnAction) -> Result<(), HostError> {
        let Some(session) = self.chat_of(window)?.session else { return Ok(()) };
        match action {
            TurnAction::Read => self.workspace.reviews.start_over(&session),
            action => self.read_on(window, session, action)?,
        }
        Ok(())
    }

    /// Shows the changes of `session` as `action` wants to read them.
    fn read_on(&mut self, window: WindowId, session: SessionId, action: TurnAction) -> Result<(), HostError> {
        let Some(ChatFound::Is(Some(files))) = self.workspace.reviews.of(&session).cloned() else { return Ok(()) };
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
