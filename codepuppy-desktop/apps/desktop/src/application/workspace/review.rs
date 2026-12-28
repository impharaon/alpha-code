//! What the last turn of a chat changed. The engine compared the files before and after it and says so
//! when it is asked; that happens while a window shows it, once more after every step of the turn. How far
//! a window has opened it is its own.

use std::cell::RefCell;

use codepuppy_ui::diff_line_path;
use codepuppy_workspace::{
    ChatFound, ChatReads, REVIEW_SPLIT_WIDTH, ReviewNote, ReviewRow, ReviewView, TurnReview, block_row,
};
use feature_workspace::{TURN_KEY, TurnAction, TurnChangesView, TurnState};

use super::chat_reads::ChatReader;
use super::comments::Jump;
use super::*;
use crate::application::engine_events::Wanted;
use crate::bindings::review as review_binding;
use crate::shell::SystemAsk;

/// The changes of the last turn of the chats that windows show; `None` under no version control, where
/// nothing is ever compared.
pub(super) type TurnReviews = ChatReads<Option<TurnReview>>;

const CHANGES: ChatReader<Option<TurnReview>> =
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
    /// The comment that is being written about a line of `session`.
    pub writing: Option<codepuppy_session::CommentWriting>,
    /// The line it goes to.
    pub jump: Option<Jump>,
}

/// The rows a window drew, and what they were made of.
struct Composed {
    review: TurnReview,
    view: ReviewView,
    has_room: bool,
    notes: Vec<ReviewNote>,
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
        if self.is_of(session) { self.view.clone() } else { ReviewView::default() }
    }

    /// Whether what the window opened and writes is of `session`.
    pub(super) fn is_of(&self, session: &SessionId) -> bool {
        self.session.as_ref() == Some(session)
    }

    /// How the window reads `session`, to change it. What it was writing about another chat was
    /// [left there](HostCore::leave_other_comment).
    pub(super) fn view_for(&mut self, session: &SessionId) -> &mut ReviewView {
        if !self.is_of(session) {
            self.view = ReviewView::default();
            self.session = Some(session.clone());
            self.writing = None;
        }
        &mut self.view
    }

    /// The rows of `review`, the changes of `session`, with `notes` under their lines.
    pub(super) fn rows<'a>(
        &self,
        session: &SessionId,
        review: &'a TurnReview,
        notes: &[ReviewNote],
    ) -> Vec<ReviewRow<'a>> {
        self.view_of(session).rows(&review.files, notes, self.has_room())
    }

    fn has_room(&self) -> bool {
        self.width.is_none_or(|width| width >= REVIEW_SPLIT_WIDTH)
    }

    /// The rows of `review`, with `notes` under their lines. They are made once for as long as nothing about them
    /// changes.
    fn compose(&self, session: &SessionId, review: &TurnReview, notes: Vec<ReviewNote>) -> TurnChangesView {
        let (view, has_room) = (self.view_of(session), self.has_room());
        let mut composed = self.composed.borrow_mut();
        let known = composed.as_ref().filter(|known| {
            Arc::ptr_eq(&known.review.files, &review.files)
                && (&known.view, known.has_room, &known.notes) == (&view, has_room, &notes)
        });
        if let Some(known) = known {
            return known.shown.clone();
        }
        let shown = review_binding::changes(&review.files, &view, &notes, has_room);
        *composed = Some(Composed { review: review.clone(), view, has_room, notes, shown: shown.clone() });
        shown
    }
}

/// The way to the line in `row`, to scroll to.
pub(super) fn line_path(rows: &[ReviewRow<'_>], row: usize) -> String {
    use codepuppy_workspace::ReviewShown::{Fold, Line, Pair};
    let is_line = |row: &ReviewRow<'_>| matches!(row.shown, Line(_) | Pair(..) | Fold { .. });
    let before = rows[..row].iter().rposition(|row| !is_line(row));
    diff_line_path(TURN_KEY, before.map_or(0, |at| at + 1), row)
}

impl HostCore {
    /// What `window` shows of the last turn of its chat. A chat without a turn changed nothing.
    pub(super) fn turn_state(&self, window: WindowId, state: &WindowState) -> TurnState {
        let Some(session) = state.chat.as_ref().and_then(|chat| chat.session.as_ref()) else {
            return TurnState::Clean;
        };
        match self.workspace.reviews.of(session) {
            None | Some(ChatFound::Reading) => TurnState::Reading,
            Some(ChatFound::Failed) => TurnState::Failed,
            Some(ChatFound::Is(None)) => TurnState::NoRepository,
            Some(ChatFound::Is(Some(review))) if review.files.is_empty() => TurnState::Clean,
            Some(ChatFound::Is(Some(review))) => {
                let (places, notes) = self.line_notes(window, session, review);
                let shown = state.parts.workspace().review.compose(session, review, places);
                TurnState::Changed(TurnChangesView { notes, ..shown })
            }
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
                Ok(Ok(review)) => ChatFound::Is(review),
                Ok(Err(_)) | Err(_) => ChatFound::Failed,
            })
        });
    }

    /// The engine that was started to say what `session` changed runs, or does not.
    pub(in crate::application) fn changes_engine_started(&mut self, session: SessionId, runs: bool) {
        self.workspace.reviews.engine_started(&session, runs);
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
        let Some(ChatFound::Is(Some(review))) = self.workspace.reviews.of(&session).cloned() else { return Ok(()) };
        let files = &review.files;
        let place = |path: &str| files.iter().position(|file| file.path == path);
        self.leave_other_comment(window, &session);
        let mut own = self.own::<WorkspaceScope>();
        let view = own.window(window).ok_or(HostError::UnknownWindow)?.review.view_for(&session);
        match action {
            TurnAction::Read => {}
            TurnAction::Split(split) => view.split = split,
            TurnAction::ToggleAll => view.toggle_all(files),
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
            TurnAction::GoOn { path, onwards } => {
                let Some(at) = place(&path) else { return Ok(()) };
                view.go(&files[at], onwards);
                let block = view.block(&files[at]);
                let (notes, _) = self.line_notes(window, &session, &review);
                let Some(state) = self.windows.get(&window) else { return Ok(()) };
                let rows = state.parts.workspace().review.rows(&session, &review, &notes);
                let way = block_row(files, &rows, at, block).map(|row| line_path(&rows, row));
                if let Some(way) = way {
                    self.windows.ask_system(window, SystemAsk::Reveal(way));
                }
            }
            action => self.act_on_comments(window, &session, &review, action),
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
            core.windows.redraw(window);
        }
    }
}
