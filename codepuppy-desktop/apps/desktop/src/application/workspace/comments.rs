//! What a window writes about lines of the changes of a turn: which comments stand under their lines, the one
//! that is being written, and the way from the message they go along with back to the line. The comments
//! themselves are of the chat's draft (`codepuppy_session`).

use codepuppy_contracts::session::{CommentId, CommentedLine};
use codepuppy_session::{CommentWriting, ReviewComment};
use codepuppy_ui::host::Mods;
use codepuppy_ui::{DiffPress, I18nCatalog, diff_part_key, list_item_key};
use codepuppy_workspace::{ChatFound, ReviewNote, TurnReview, line_row};
use feature_workspace::{TURN_COMMENT_EDITOR_KEY, TURN_COMMENT_KEY, TURN_KEY, TurnAction, TurnNote};

use super::review::line_path;
use super::*;
use crate::shell::SystemAsk;
use crate::windows::{PageTextField, TextOwner};

/// The line, of the changes of this chat, that a window goes to once they are read.
pub(super) type Jump = (SessionId, CommentedLine);

/// What stands under the lines of `review`, and about which line: of `comments` and the one that is being
/// written those that are still about it.
fn notes_on(
    review: &TurnReview,
    comments: &[ReviewComment],
    writing: Option<&CommentWriting>,
    catalog: &I18nCatalog,
) -> (Vec<ReviewNote>, Vec<TurnNote>) {
    let place = |CommentedLine { path, side, line, .. }: &CommentedLine| ReviewNote {
        path: path.clone(),
        side: *side,
        line: *line,
    };
    let editor = |writing: &CommentWriting| editor(writing, catalog);
    let writing = writing.filter(|writing| review.still_has(&writing.line));
    let mut notes = Vec::new();
    for comment in comments.iter().filter(|comment| review.still_has(&comment.line)) {
        let written = || TurnNote::Written { id: comment.id, text: comment.note.clone() };
        let open = writing.filter(|writing| writing.of() == Some(comment.id));
        notes.push((place(&comment.line), open.map_or_else(written, editor)));
    }
    // One whose comment went with a message is a new one now.
    let new = writing.filter(|writing| !comments.iter().any(|comment| Some(comment.id) == writing.of()));
    notes.extend(new.map(|writing| (place(&writing.line), editor(writing))));
    notes.into_iter().unzip()
}

/// `writing` as it is shown.
fn editor(writing: &CommentWriting, catalog: &I18nCatalog) -> TurnNote {
    let label = catalog.text(Message::WorkspaceTurnCommentLabel).replace("{line}", &writing.line.line.to_string());
    TurnNote::Edited { label, text: writing.text.clone(), is_new: writing.of().is_none() }
}

impl HostCore {
    /// The comments the next message of `window` takes along.
    fn comments_in(&self, window: WindowId) -> &[ReviewComment] {
        self.draft_key(window).map(|key| self.conversation.snapshot().comments_of(&key)).unwrap_or_default()
    }

    /// The comment `window` writes about the changes of `session`.
    fn writing_on(&self, window: WindowId, session: &SessionId) -> Option<&CommentWriting> {
        self.conversation.snapshot().writing_in(window).filter(|writing| writing.is_in(session))
    }

    /// What stands under the lines of `review` in `window`, and about which line.
    pub(super) fn line_notes(
        &self,
        window: WindowId,
        session: &SessionId,
        review: &TurnReview,
    ) -> (Vec<ReviewNote>, Vec<TurnNote>) {
        let Some(state) = self.windows.get(&window) else { return (Vec::new(), Vec::new()) };
        let catalog = I18nCatalog::new(state.summary.locale);
        notes_on(review, self.comments_in(window), self.writing_on(window, session), &catalog)
    }

    /// The comment `window` writes about a line that the changes of its chat do not have, now or as long as they are
    /// not known.
    pub(super) fn loose_comment(&self, window: WindowId) -> Option<TurnNote> {
        let state = self.windows.get(&window)?;
        let session = state.chat.as_ref()?.session.as_ref()?;
        let writing = self.writing_on(window, session)?;
        let is_there = self.workspace.reviews.known(session).is_some_and(|review| review.still_has(&writing.line));
        (!is_there).then(|| editor(writing, &I18nCatalog::new(state.summary.locale)))
    }

    /// Whether `line` is of an older turn, or of a file that changed again, as far as the changes of `session`
    /// were read.
    pub(in crate::application) fn is_outdated(&self, session: Option<&SessionId>, line: &CommentedLine) -> bool {
        let review = session.and_then(|session| self.workspace.reviews.known(session));
        review.is_some_and(|review| !review.still_has(line))
    }

    /// Does what `action` asks of the comments on `review`, the changes of `session` that `window` shows; `None` as
    /// long as they are not known.
    pub(super) fn act_on_comments(
        &mut self,
        window: WindowId,
        session: &SessionId,
        review: Option<&TurnReview>,
        action: TurnAction,
    ) -> Result<(), HostError> {
        match action {
            TurnAction::Comment { turn, path, patch, side, line } => {
                let line = review.and_then(|review| review.commented(&turn, (&path, &patch), side, line));
                let line = line.ok_or(HostError::OperationRefused(Message::AppItemChanged))?;
                self.begin_comment(window, line, None);
            }
            TurnAction::EditComment(id) => {
                let there = self.comments_in(window).iter().find(|comment| comment.id == id);
                if let Some(line) = there.map(|comment| comment.line.clone()) {
                    self.begin_comment(window, line, Some(id));
                }
            }
            TurnAction::RemoveComment(id) => self.own::<ConversationScope>().remove_comment(window, id),
            TurnAction::SaveComment | TurnAction::CancelComment => {
                self.hold_comment(window);
                let ended = self.conversation.end_comment(window, action == TurnAction::SaveComment);
                if let (Some(writing), Some(review)) = (ended, review) {
                    self.back_to_line(window, session, review, &writing);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The comment `window` writes has what the input method still holds of it, before it is put down.
    pub(in crate::application) fn hold_comment(&mut self, window: WindowId) {
        self.windows.redraw(window);
        let composing = self.windows.get_mut(&window).and_then(|state| state.page_composing.as_mut());
        let held = composing.filter(|open| open.field == TURN_COMMENT_KEY).map(|open| std::mem::take(&mut open.shown));
        if let (Some(held), Some(writing)) = (held, self.conversation.snapshot().writing_in(window)) {
            let text = writing.text.clone() + &held;
            self.conversation.type_comment(window, text);
        }
    }

    /// The application ends: what is being written on lines is with them, in every window.
    pub(in crate::application) fn put_comments_down(&mut self) {
        self.windows.ids().into_iter().for_each(|window| self.hold_comment(window));
        self.conversation.put_comments_down();
    }

    /// `window` opens something of the changes of `session`: what it writes about those of another chat stays there.
    pub(super) fn leave_other_comment(&mut self, window: WindowId, session: &SessionId) {
        if self.conversation.snapshot().writing_in(window).is_some_and(|writing| !writing.is_in(session)) {
            self.hold_comment(window);
            self.conversation.put_comment_down(window);
        }
    }

    /// The comment `window` writes, when `key` is that of its field.
    pub(in crate::application) fn comment_text(&self, window: WindowId, key: &str) -> Option<(PageTextField, String)> {
        let writing = self.conversation.snapshot().writing_in(window).filter(|_| key == TURN_COMMENT_KEY)?;
        Some((PageTextField::LineComment, writing.text.clone()))
    }

    /// The window writes on `line`: a new comment, or the one that is there. What it wrote before stays with its own
    /// line, and the one it writes already goes on.
    fn begin_comment(&mut self, window: WindowId, line: CommentedLine, of: Option<CommentId>) {
        let Some(draft) = self.draft_key(window) else { return };
        if self.text_owner(window, TURN_COMMENT_KEY) != Some(TextOwner::Comment(line.clone(), of)) {
            self.hold_comment(window);
            self.conversation.begin_comment(draft, line, of);
        }
        self.windows.ask_system(window, SystemAsk::Focus(TURN_COMMENT_KEY));
        self.windows.ask_system(window, SystemAsk::Reveal(TURN_COMMENT_EDITOR_KEY.to_owned()));
    }

    /// The keyboard goes back to where a comment on `line` was begun: to the button of a new one, or to the line of
    /// the one that was changed.
    fn back_to_line(&mut self, window: WindowId, session: &SessionId, review: &TurnReview, writing: &CommentWriting) {
        let CommentedLine { path, side, line, .. } = &writing.line;
        let Some(file) = review.files.iter().position(|file| file.path == *path) else { return };
        let rows = self.rows_in(window, session, review);
        let Some(row) = line_row(&rows, file, *side, *line) else { return };
        let button = diff_part_key(TURN_KEY, row, DiffPress::Comment(*side));
        let key = if writing.of().is_none() { button } else { list_item_key(TURN_KEY, row) };
        self.windows.ask_system(window, SystemAsk::FocusPart(key));
    }

    /// `window` typed `text` as its comment.
    pub(in crate::application) fn type_comment(&mut self, window: WindowId, text: String) {
        self.conversation.type_comment(window, text);
        self.windows.redraw(window);
    }

    /// `window` is to go to `line` once it has the changes of its chat.
    pub(in crate::application) fn go_to_line(&mut self, window: WindowId, line: CommentedLine) {
        let session = self.draft_key(window).and_then(|key| key.session);
        let jump = session.map(|session| (session, line));
        if let Some(part) = self.own::<WorkspaceScope>().window(window) {
            part.review.jump = jump;
        }
        self.follow_jumps();
    }

    /// Takes every window whose changes are there by now to the line it waits for.
    pub(super) fn follow_jumps(&mut self) {
        for window in self.windows.ids() {
            self.open_written(window);
            let Some(state) = self.windows.get(&window) else { continue };
            let Some((session, _)) = &state.parts.workspace().review.jump else { continue };
            let is_there = state.chat.as_ref().is_some_and(|chat| chat.session.as_ref() == Some(session));
            let review = match self.workspace.reviews.of(session) {
                None | Some(ChatFound::Reading) if is_there => continue,
                Some(ChatFound::Is(Some(review))) if is_there => Some(review.clone()),
                _ => None,
            };
            let jump = self.own::<WorkspaceScope>().window(window).and_then(|part| part.review.jump.take());
            if let (Some(review), Some((session, line))) = (review, jump) {
                self.show_line(window, session, &review, &line);
            }
        }
    }

    /// A comment that `window` goes on with from an earlier run is in sight: its file is open, unless the window opened
    /// something of these changes itself.
    fn open_written(&mut self, window: WindowId) {
        let Some(session) = self.draft_key(window).and_then(|key| key.session) else { return };
        let path = self.writing_on(window, &session).map(|writing| &writing.line.path);
        let mut files = self.workspace.reviews.known(&session).into_iter().flat_map(|review| review.files.iter());
        let Some(file) = files.find(|file| Some(&file.path) == path).cloned() else { return };
        if let Some(part) = self.own::<WorkspaceScope>().window(window).filter(|part| !part.review.is_of(&session)) {
            part.review.view_for(&session).open(&file);
        }
    }

    /// Shows `line` in the changes of `session` in `window`, in the middle and with the keyboard. If it is not as
    /// it was any more, its file is shown.
    fn show_line(&mut self, window: WindowId, session: SessionId, review: &TurnReview, line: &CommentedLine) {
        let Some(at) = review.files.iter().position(|file| file.path == line.path) else { return };
        self.leave_other_comment(window, &session);
        let mut own = self.own::<WorkspaceScope>();
        let Some(part) = own.window(window).map(|part| &mut part.review) else { return };
        let view = part.view_for(&session);
        let is_there = review.still_has(line) && view.show(&review.files[at], line.side, line.line);
        view.open(&review.files[at]);
        let rows = self.rows_in(window, &session, review);
        let ask = if is_there {
            let row = line_row(&rows, at, line.side, line.line);
            row.map(|row| SystemAsk::Centre { path: line_path(&rows, row), row: list_item_key(TURN_KEY, row) })
        } else {
            let head = rows.iter().position(|row| row.file == at);
            head.map(|row| SystemAsk::FocusPart(diff_part_key(TURN_KEY, row, DiffPress::Open)))
        };
        drop(rows);
        if let Some(ask) = ask {
            self.windows.ask_system(window, ask);
        }
        self.windows.redraw(window);
    }
}

impl DesktopHost {
    /// A key in the comment that is being written: Escape gives it up, and Return with ⌘ or Ctrl ends it. Alone it
    /// begins a line, as in every text that has some.
    pub(crate) fn comment_key(&self, window: WindowId, event: &KeyEvent) -> bool {
        let action = match event.key {
            Key::Escape if event.mods == Mods::NONE => TurnAction::CancelComment,
            Key::Enter if event.mods.cmd || event.mods.ctrl => TurnAction::SaveComment,
            _ => return false,
        };
        let taken = self.workspace_action(window, WorkspaceAction::Review(action));
        self.record_intent_result(window, taken);
        true
    }
}
