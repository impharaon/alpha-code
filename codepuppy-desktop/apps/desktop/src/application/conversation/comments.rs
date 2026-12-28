//! What was written on lines of the changes and goes along with the next message of a chat: over the composer, on
//! its way out, and back to the line it is about.

use codepuppy_contracts::session::{CommentId, CommentedLine};
use codepuppy_session::slash_call;
use feature_conversation::CommentChipView;
use feature_workspace::ReviewShown;

use super::*;

/// The comment a window writes on its page is one of the [`SessionService`].
impl ConversationScope {
    pub(in crate::application) fn begin_comment(
        &mut self,
        draft: DraftKey,
        line: CommentedLine,
        of: Option<CommentId>,
    ) {
        self.session.begin_comment(draft, line, of);
    }

    pub(in crate::application) fn type_comment(&mut self, window: WindowId, text: String) {
        self.session.type_comment(window, text);
    }

    pub(in crate::application) fn put_comment_down(&mut self, window: WindowId) -> Option<CommentedLine> {
        self.session.put_comment_down(window).map(|writing| writing.line)
    }

    pub(in crate::application) fn give_up_comment(&mut self, window: WindowId) -> Option<CommentedLine> {
        self.session.give_up_comment(window).map(|writing| writing.line)
    }

    pub(in crate::application) fn put_comments_down(&mut self) {
        self.session.put_comments_down();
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
            is_outdated: self.is_outdated(session, &comment.line),
        };
        comments.iter().map(chip).collect()
    }

    /// The lines the message of `key` takes comments along about that are of an older turn.
    pub(super) fn outdated_lines(&self, key: &DraftKey) -> Vec<CommentedLine> {
        let comments = self.conversation.snapshot().comments_of(key).iter();
        let outdated = comments.filter(|comment| self.is_outdated(key.session.as_ref(), &comment.line));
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

    pub(in crate::application) fn remove_comment(&mut self, window: WindowId, id: CommentId) {
        let Some(key) = self.draft_key(window) else { return };
        self.conversation.session.remove_comment(&key, id);
        self.windows.redraw(window);
    }

    /// The line the comment `id` over the composer of `window` is about.
    fn commented_line(&self, window: WindowId, id: CommentId) -> Option<CommentedLine> {
        let comments = self.conversation.snapshot().comments_of(&self.draft_key(window)?);
        comments.iter().find(|comment| comment.id == id).map(|comment| comment.line.clone())
    }
}

impl DesktopHost {
    /// Shows `window` the line the comment `id` over its composer is about.
    pub(super) fn show_comment(&self, window: WindowId, id: CommentId) -> Result<(), HostError> {
        let Some(line) = self.core.borrow().commented_line(window, id) else { return Ok(()) };
        self.show_column(window, Column::Rail, true);
        self.workspace_action(window, WorkspaceAction::ShowReview(ReviewShown::Turn))?;
        self.core.borrow_mut().go_to_line(window, line);
        Ok(())
    }
}
