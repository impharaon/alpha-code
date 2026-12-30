//! What a window writes about lines of the changes of a turn: which comments stand under their lines, the one
//! that is being written, and the way from the message they go along with back to the line. The comments
//! themselves are of the chat's draft (`codepuppy_session`).

use codepuppy_contracts::session::CommentedLine;
use codepuppy_session::{CommentWriting, ReviewComment};
use codepuppy_ui::host::Mods;
use codepuppy_ui::{DiffPress, I18nCatalog, diff_part_key, list_item_key};
use codepuppy_workspace::{ChatFound, ReviewNote, TurnReview, line_row};
use feature_workspace::{TURN_KEY, TurnAction, TurnNote};

use super::review::line_path;
use super::*;
use crate::shell::SystemAsk;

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

impl WorkspaceScope {
    /// Whether `line` is of an older turn, or of a file that changed again, as far as the changes of `session`
    /// were read.
    pub(in crate::application) fn is_outdated(&self, session: Option<&SessionId>, line: &CommentedLine) -> bool {
        let review = session.and_then(|session| self.reviews.known(session));
        review.is_some_and(|review| !review.still_has(line))
    }
}

/// What a window writes is of the conversations, and what it writes about of the workspace: each of these joins the two.
impl HostCore {
    /// What stands under the lines of `review` in `window`, and about which line.
    pub(super) fn line_notes(
        &self,
        window: WindowId,
        session: &SessionId,
        review: &TurnReview,
    ) -> (Vec<ReviewNote>, Vec<TurnNote>) {
        let Some(state) = self.windows.get(&window) else { return (Vec::new(), Vec::new()) };
        let (snapshot, catalog) = (self.conversation.snapshot(), I18nCatalog::new(state.summary.locale));
        let comments = self.draft_key(window).map(|key| snapshot.comments_of(&key)).unwrap_or_default();
        notes_on(review, comments, snapshot.writing_on(window, session), &catalog)
    }

    /// The comment `window` writes about a line that the changes of its chat do not have, now or as long as they are
    /// not known.
    pub(super) fn loose_comment(&self, window: WindowId) -> Option<TurnNote> {
        let state = self.windows.get(&window)?;
        let session = state.chat.as_ref()?.session.as_ref()?;
        let writing = self.conversation.snapshot().writing_on(window, session)?;
        let is_there = self.workspace.reviews.known(session).is_some_and(|review| review.still_has(&writing.line));
        (!is_there).then(|| editor(writing, &I18nCatalog::new(state.summary.locale)))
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
                self.own::<ConversationScope>().begin_comment(window, line, None);
            }
            TurnAction::EditComment(id) => self.own::<ConversationScope>().edit_comment(window, id),
            TurnAction::RemoveComment(id) => self.own::<ConversationScope>().remove_comment(window, id),
            TurnAction::SaveComment | TurnAction::CancelComment => {
                let is_kept = action == TurnAction::SaveComment;
                let ended = self.own::<ConversationScope>().end_comment(window, is_kept);
                if let (Some(writing), Some(review)) = (ended, review) {
                    self.back_to_line(window, session, review, &writing);
                }
            }
            _ => {}
        }
        Ok(())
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
        let path = self.conversation.snapshot().writing_on(window, &session).map(|writing| &writing.line.path);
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
        self.own::<ConversationScope>().leave_other_comment(window, &session);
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
