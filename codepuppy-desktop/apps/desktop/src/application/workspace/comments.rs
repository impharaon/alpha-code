//! What a window writes about lines of the changes of a turn: which comments stand under their lines, the one
//! that is being written, and the way from the message they go along with back to the line. The comments
//! themselves are of the chat's draft (`codepuppy_session`).

use codepuppy_contracts::session::{CommentId, CommentedLine};
use codepuppy_session::ReviewComment;
use codepuppy_ui::host::Mods;
use codepuppy_ui::{DiffPress, I18nCatalog, diff_part_key, list_item_key};
use codepuppy_workspace::{ReviewNote, TurnReview, line_row};
use feature_workspace::{TURN_COMMENT_EDITOR_KEY, TURN_COMMENT_KEY, TURN_KEY, TurnAction, TurnNote};

use super::chat_reads::ChatFound;
use super::review::{ReviewPart, line_path};
use super::*;
use crate::shell::SystemAsk;

/// A comment that is being written. The line is the one it was begun on, whatever the file becomes meanwhile.
pub(super) struct Writing {
    line: CommentedLine,
    /// The comment that gets this text; a new one is none yet.
    of: Option<CommentId>,
    text: String,
}

/// The line, of the changes of this chat, that a window goes to once they are read.
pub(super) type Jump = (SessionId, CommentedLine);

impl ReviewPart {
    /// The text of the comment that is being written.
    pub(super) fn comment_text(&self) -> Option<&str> {
        self.writing.as_ref().map(|writing| writing.text.as_str())
    }

    /// What stands under the lines of `review`, the changes of `session`, and about which line: of `comments`
    /// those that are still about it, and the one that is being written.
    pub(super) fn notes(
        &self,
        session: &SessionId,
        review: &TurnReview,
        comments: &[ReviewComment],
        catalog: &I18nCatalog,
    ) -> (Vec<ReviewNote>, Vec<TurnNote>) {
        let place = |CommentedLine { path, side, line, .. }: &CommentedLine| ReviewNote {
            path: path.clone(),
            side: *side,
            line: *line,
        };
        let editor = |writing: &Writing| {
            let label = catalog.text(Message::WorkspaceTurnCommentLabel);
            let label = label.replace("{line}", &writing.line.line.to_string());
            TurnNote::Edited { label, text: writing.text.clone(), is_new: writing.of.is_none() }
        };
        let writing = self.writing.as_ref().filter(|_| self.is_of(session));
        let mut notes = Vec::new();
        for comment in comments.iter().filter(|comment| review.still_has(&comment.line)) {
            let written = || TurnNote::Written { id: comment.id, text: comment.note.clone() };
            let open = writing.filter(|writing| writing.of == Some(comment.id));
            notes.push((place(&comment.line), open.map_or_else(written, editor)));
        }
        let new = writing.filter(|writing| writing.of.is_none());
        notes.extend(new.map(|writing| (place(&writing.line), editor(writing))));
        notes.into_iter().unzip()
    }
}

impl HostCore {
    /// The comments the next message of `window` takes along.
    fn comments_in(&self, window: WindowId) -> &[ReviewComment] {
        self.draft_key(window).map(|key| self.conversation.snapshot().comments_of(&key)).unwrap_or_default()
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
        state.parts.workspace().review.notes(session, review, self.comments_in(window), &catalog)
    }

    /// Whether `line` is of an older turn, or of a file that changed again, as far as the changes of `session`
    /// were read.
    pub(in crate::application) fn is_outdated(&self, session: Option<&SessionId>, line: &CommentedLine) -> bool {
        let found = session.and_then(|session| self.workspace.reviews.of(session));
        matches!(found, Some(ChatFound::Is(Some(review))) if !review.still_has(line))
    }

    /// Does what `action` asks of the comments on `review`, the changes of `session` that `window` shows.
    pub(super) fn act_on_comments(
        &mut self,
        window: WindowId,
        session: &SessionId,
        review: &TurnReview,
        action: TurnAction,
    ) {
        match action {
            TurnAction::Comment { path, side, line } => {
                let line = review.commented(&path, side, line);
                self.begin_comment(window, line.map(|line| Writing { line, of: None, text: String::new() }));
            }
            TurnAction::EditComment(id) => {
                let found = self.comments_in(window).iter().find(|comment| comment.id == id).cloned();
                self.begin_comment(window, found.map(|it| Writing { line: it.line, of: Some(id), text: it.note }));
            }
            TurnAction::RemoveComment(id) => self.remove_comment(window, id),
            TurnAction::SaveComment | TurnAction::CancelComment => {
                let is_saved = action == TurnAction::SaveComment;
                let mut own = self.own::<WorkspaceScope>();
                let writing = own.window(window).map(|part| &mut part.review.writing);
                // Without a word it is no comment yet.
                let ends = |writing: &mut Writing| !is_saved || !writing.text.trim().is_empty();
                let Some(writing) = writing.and_then(|writing| writing.take_if(ends)) else { return };
                if is_saved {
                    self.write_comment(window, writing.of, writing.line.clone(), writing.text.trim().to_owned());
                }
                self.back_to_line(window, session, review, &writing);
            }
            _ => {}
        }
    }

    /// The window writes `writing`, in place of what it wrote before. A line that is not there any more has none.
    fn begin_comment(&mut self, window: WindowId, writing: Option<Writing>) {
        let Some(writing) = writing else { return };
        if let Some(part) = self.own::<WorkspaceScope>().window(window) {
            part.review.writing = Some(writing);
        }
        self.windows.ask_system(window, SystemAsk::Focus(TURN_COMMENT_KEY));
        self.windows.ask_system(window, SystemAsk::Reveal(TURN_COMMENT_EDITOR_KEY.to_owned()));
    }

    /// The keyboard goes back to where `writing` was begun: to the button of a new comment, or to the line of
    /// the one that was changed.
    fn back_to_line(&mut self, window: WindowId, session: &SessionId, review: &TurnReview, writing: &Writing) {
        let CommentedLine { path, side, line, .. } = &writing.line;
        let Some(file) = review.files.iter().position(|file| file.path == *path) else { return };
        let (notes, _) = self.line_notes(window, session, review);
        let Some(state) = self.windows.get(&window) else { return };
        let Some(row) = line_row(&state.parts.workspace().review.rows(session, review, &notes), file, *side, *line)
        else {
            return;
        };
        let button = diff_part_key(TURN_KEY, row, DiffPress::Comment(*side));
        let key = if writing.of.is_none() { button } else { list_item_key(TURN_KEY, row) };
        self.windows.ask_system(window, SystemAsk::FocusPart(key));
    }

    /// `window` typed `text` as its comment.
    pub(in crate::application) fn type_comment(&mut self, window: WindowId, text: String) {
        let mut own = self.own::<WorkspaceScope>();
        if let Some(writing) = own.window(window).and_then(|part| part.review.writing.as_mut()) {
            writing.text = text;
        }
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

    /// Shows `line` in the changes of `session` in `window`, in the middle and with the keyboard. If it is not as
    /// it was any more, its file is shown.
    fn show_line(&mut self, window: WindowId, session: SessionId, review: &TurnReview, line: &CommentedLine) {
        let Some(at) = review.files.iter().position(|file| file.path == line.path) else { return };
        let mut own = self.own::<WorkspaceScope>();
        let Some(part) = own.window(window).map(|part| &mut part.review) else { return };
        let view = part.view_for(&session);
        let is_there = review.still_has(line) && view.show(&review.files[at], line.side, line.line);
        view.open(&review.files[at]);
        let (notes, _) = self.line_notes(window, &session, review);
        let Some(state) = self.windows.get(&window) else { return };
        let rows = state.parts.workspace().review.rows(&session, review, &notes);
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
    /// A key in the comment that is being written: Escape gives it up, Return with ⌘ or Ctrl ends it, and Return
    /// alone begins a line.
    pub(crate) fn comment_key(&self, window: WindowId, event: &KeyEvent) -> bool {
        let action = match event.key {
            Key::Escape if event.mods == Mods::NONE => TurnAction::CancelComment,
            Key::Enter if event.mods.cmd || event.mods.ctrl => TurnAction::SaveComment,
            Key::Enter => {
                let mut core = self.core.borrow_mut();
                let state = core.windows.get(&window);
                let text =
                    state.and_then(|state| state.parts.workspace().comment_text()).map(|text| format!("{text}\n"));
                if let Some(text) = text {
                    core.type_comment(window, text);
                }
                return true;
            }
            _ => return false,
        };
        let taken = self.workspace_action(window, WorkspaceAction::Review(action));
        self.record_intent_result(window, taken);
        true
    }
}
