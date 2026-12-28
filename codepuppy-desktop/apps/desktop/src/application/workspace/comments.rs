//! What a window writes about lines of the changes of a turn: which comments stand under their lines, the one
//! that is being written, and the way from the message they go along with back to the line. The comments
//! themselves are of the chat's draft (`codepuppy_session`).

use codepuppy_contracts::session::{CommentId, CommentedLine};
use codepuppy_session::{CommentWriting, DraftKey, ReviewComment};
use codepuppy_ui::host::Mods;
use codepuppy_ui::{DiffPress, I18nCatalog, diff_part_key, list_item_key};
use codepuppy_workspace::{ChatFound, ReviewNote, TurnReview, line_row};
use feature_workspace::{TURN_COMMENT_EDITOR_KEY, TURN_COMMENT_KEY, TURN_KEY, TurnAction, TurnNote};

use super::review::{ReviewPart, line_path};
use super::*;
use crate::shell::SystemAsk;
use crate::windows::TextOwner;

/// The line, of the changes of this chat, that a window goes to once they are read.
pub(super) type Jump = (SessionId, CommentedLine);

impl ReviewPart {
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
        let editor = |writing: &CommentWriting| {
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
        // One whose comment went with a message is a new one now.
        let new = writing.filter(|writing| !comments.iter().any(|comment| Some(comment.id) == writing.of));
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
            // A line that is not there any more has none.
            TurnAction::Comment { path, side, line } => {
                if let Some(line) = review.commented(&path, side, line) {
                    self.begin_comment(window, line, None);
                }
            }
            TurnAction::EditComment(id) => {
                let there = self.comments_in(window).iter().find(|comment| comment.id == id);
                if let Some(line) = there.map(|comment| comment.line.clone()) {
                    self.begin_comment(window, line, Some(id));
                }
            }
            TurnAction::RemoveComment(id) => self.remove_comment(window, id),
            TurnAction::SaveComment | TurnAction::CancelComment => {
                let Some(writing) = self.take_writing(window) else { return };
                if action == TurnAction::SaveComment && !self.conversation.put_comment_down(&writing) {
                    return self.write(window, writing);
                }
                self.back_to_line(window, session, review, &writing);
            }
            _ => {}
        }
    }

    /// Takes what `window` writes about a line, with what the input method still holds of it.
    fn take_writing(&mut self, window: WindowId) -> Option<CommentWriting> {
        self.windows.redraw(window);
        let composing = self.windows.get_mut(&window)?.page_composing.as_mut();
        let held = composing.filter(|open| open.field == TURN_COMMENT_KEY).map(|open| std::mem::take(&mut open.shown));
        let mut writing = self.own::<WorkspaceScope>().window(window)?.review.writing.take()?;
        writing.text += &held.unwrap_or_default();
        Some(writing)
    }

    /// `window` writes `writing`.
    fn write(&mut self, window: WindowId, writing: CommentWriting) {
        if let Some(part) = self.own::<WorkspaceScope>().window(window) {
            part.review.writing = Some(writing);
        }
    }

    /// `window` opens something of the changes of `session`: what it writes about those of another chat stays there.
    pub(super) fn leave_other_comment(&mut self, window: WindowId, session: &SessionId) {
        let is_other = |state: &WindowState| !state.parts.workspace().review.is_of(session);
        if self.windows.get(&window).is_some_and(is_other)
            && let Some(writing) = self.take_writing(window)
        {
            self.conversation.put_comment_down(&writing);
        }
    }

    /// The user removed what `is_gone` names, a draft or a comment of it: what was being written there goes with it.
    pub(in crate::application) fn forget_writing(&mut self, is_gone: impl Fn(&DraftKey, Option<CommentId>) -> bool) {
        for window in self.windows.ids() {
            if let Some(part) = self.own::<WorkspaceScope>().window(window) {
                part.review.writing.take_if(|writing| is_gone(&writing.draft, writing.of));
            }
        }
    }

    /// The window writes on `line`: a new comment, or the one that is there. What it wrote before stays with its own
    /// line, and the one it writes already goes on.
    fn begin_comment(&mut self, window: WindowId, line: CommentedLine, of: Option<CommentId>) {
        let Some(draft) = self.draft_key(window) else { return };
        if self.text_owner(window, TURN_COMMENT_KEY) != Some(TextOwner::Comment(line.clone(), of)) {
            if let Some(before) = self.take_writing(window) {
                self.conversation.put_comment_down(&before);
            }
            let writing = self.conversation.begin_comment(draft, line, of);
            self.write(window, writing);
        }
        self.windows.ask_system(window, SystemAsk::Focus(TURN_COMMENT_KEY));
        self.windows.ask_system(window, SystemAsk::Reveal(TURN_COMMENT_EDITOR_KEY.to_owned()));
    }

    /// The keyboard goes back to where `writing` was begun: to the button of a new comment, or to the line of
    /// the one that was changed.
    fn back_to_line(&mut self, window: WindowId, session: &SessionId, review: &TurnReview, writing: &CommentWriting) {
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
        self.leave_other_comment(window, &session);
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
