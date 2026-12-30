//! What was written on lines of the changes and goes along with the next message of a chat: over the composer, on
//! its way out, and back to the line it is about.

use codepuppy_contracts::session::{CommentId, CommentedLine};
use codepuppy_session::{CommentWriting, slash_call};
use feature_conversation::CommentChipView;
use feature_workspace::{ReviewShown, TURN_COMMENT_EDITOR_KEY, TURN_COMMENT_KEY};

use super::*;

impl ConversationScope {
    /// The comment `window` writes, when `key` is that of its field.
    pub(in crate::application) fn comment_text(&self, window: WindowId, key: &str) -> Option<(PageTextField, String)> {
        let writing = self.snapshot().writing_in(window).filter(|_| key == TURN_COMMENT_KEY)?;
        Some((PageTextField::LineComment, writing.text.clone()))
    }

    /// The line the comment `id` over the composer of `key` is about.
    fn commented_line(&self, key: &DraftKey, id: CommentId) -> Option<CommentedLine> {
        let comment = self.snapshot().comments_of(key).iter().find(|comment| comment.id == id)?;
        Some(comment.line.clone())
    }
}

/// The comment a window writes on its page is one of the [`SessionService`].
impl Own<'_, ConversationScope> {
    /// The window writes on `line`: a new comment, or the one that is there. What it wrote before stays with its own
    /// line, and the one it writes already goes on.
    pub(in crate::application) fn begin_comment(
        &mut self,
        window: WindowId,
        line: CommentedLine,
        of: Option<CommentId>,
    ) {
        let Some(draft) = self.draft_key(window) else { return };
        let is_it = |writing: &CommentWriting| writing.line == line && writing.of() == of;
        if !self.snapshot().writing_in(window).is_some_and(is_it) {
            self.hold_comment(window);
            self.session.begin_comment(draft, line, of);
        }
        self.ask_system(window, SystemAsk::Focus(TURN_COMMENT_KEY));
        self.ask_system(window, SystemAsk::Reveal(TURN_COMMENT_EDITOR_KEY.to_owned()));
    }

    /// The window goes on with the comment `id` over its composer, on the line of it.
    pub(in crate::application) fn edit_comment(&mut self, window: WindowId, id: CommentId) {
        let line = self.draft_key(window).and_then(|key| self.commented_line(&key, id));
        if let Some(line) = line {
            self.begin_comment(window, line, Some(id));
        }
    }

    /// `window` typed `text` as its comment.
    pub(in crate::application) fn type_comment(&mut self, window: WindowId, text: String) {
        self.session.type_comment(window, text);
        self.redraw(window);
    }

    /// The comment `window` writes has what the input method still holds of it, before it is put down.
    pub(in crate::application) fn hold_comment(&mut self, window: WindowId) {
        self.redraw(window);
        let held = self.take_composed(window, TURN_COMMENT_KEY);
        if let (Some(held), Some(writing)) = (held, self.snapshot().writing_in(window)) {
            let text = writing.text.clone() + &held;
            self.session.type_comment(window, text);
        }
    }

    /// The window writes no more: what it wrote is a comment when it `is_kept`. Returns what it wrote.
    pub(in crate::application) fn end_comment(&mut self, window: WindowId, is_kept: bool) -> Option<CommentWriting> {
        self.hold_comment(window);
        self.session.end_comment(window, is_kept)
    }

    /// `window` opens something of the changes of `session`: what it writes about those of another chat stays there.
    pub(in crate::application) fn leave_other_comment(&mut self, window: WindowId, session: &SessionId) {
        if self.snapshot().writing_in(window).is_some_and(|writing| !writing.is_in(session)) {
            self.hold_comment(window);
            self.session.put_comment_down(window);
        }
    }

    /// The application ends: what is being written on lines is with them, in every window.
    pub(in crate::application) fn put_comments_down(&mut self) {
        self.windows().into_iter().for_each(|window| self.hold_comment(window));
        self.session.put_comments_down();
    }

    pub(in crate::application) fn remove_comment(&mut self, window: WindowId, id: CommentId) {
        let Some(key) = self.draft_key(window) else { return };
        self.session.remove_comment(&key, id);
        self.redraw(window);
    }
}

impl HostCore {
    /// The comments over the composer of `window`.
    pub(super) fn comment_chips(&self, key: Option<&DraftKey>) -> Vec<CommentChipView> {
        let comments = key.map(|key| self.conversation.snapshot().comments_of(key)).unwrap_or_default();
        let session = key.and_then(|key| key.session.as_ref());
        let chip = |comment: &codepuppy_session::ReviewComment| CommentChipView {
            id: comment.id,
            name: comment.label(),
            is_outdated: self.workspace.is_outdated(session, &comment.line),
        };
        comments.iter().map(chip).collect()
    }

    /// The lines the message of `key` takes comments along about that are of an older turn.
    pub(super) fn outdated_lines(&self, key: &DraftKey) -> Vec<CommentedLine> {
        let comments = self.conversation.snapshot().comments_of(key).iter();
        let outdated = comments.filter(|comment| self.workspace.is_outdated(key.session.as_ref(), &comment.line));
        outdated.map(|comment| comment.line.clone()).collect()
    }

    /// What the next message of `key` says, comments and all. What its folder has a command for goes without
    /// them; while it is not known which commands there are, nothing is one.
    pub(in crate::application) fn draft_words(&self, key: &DraftKey) -> String {
        let snapshot = self.conversation.snapshot();
        let text = models_binding::draft_text(snapshot, key);
        let folder = self.chat_folder(key.window);
        let commands = folder.and_then(|folder| self.conversation.offers.get(folder)).map(|offers| &offers.commands);
        let calls = slash_call(text)
            .is_some_and(|(name, _)| commands.is_some_and(|known| known.iter().any(|command| command.name == name)));
        let outdated = self.outdated_lines(key);
        match snapshot.comments_text(key, &|line| outdated.contains(line)).filter(|_| !calls) {
            Some(comments) => format!("{text}\n{comments}"),
            None => text.to_owned(),
        }
    }
}

impl DesktopHost {
    /// Shows `window` the line the comment `id` over its composer is about.
    pub(super) fn show_comment(&self, window: WindowId, id: CommentId) -> Result<(), HostError> {
        let line = self.draft_key(window).and_then(|key| self.core.borrow().conversation.commented_line(&key, id));
        let Some(line) = line else { return Ok(()) };
        self.show_column(window, Column::Rail, true);
        self.workspace_action(window, WorkspaceAction::ShowReview(ReviewShown::Turn))?;
        self.core.borrow_mut().go_to_line(window, line);
        Ok(())
    }
}
