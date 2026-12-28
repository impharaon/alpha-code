//! What the user writes about the lines of a turn's changes, for the next message to take along.

use codepuppy_contracts::entities::MessageId;
use codepuppy_contracts::session::{ChangeSide, CommentId};
use codepuppy_ui::components::{Button, IconButton, LineComment, TextArea};
use codepuppy_ui::{DiffRow, IconName, Message, Node, UiIntent, nodes};

use crate::turn::{TurnAction, TurnPlace};

/// Key of the field a comment is written in.
pub const TURN_COMMENT_KEY: &str = "workspace/turn-comment";
/// Key of the field with its buttons.
pub const TURN_COMMENT_EDITOR_KEY: &str = "workspace/turn-comment-editor";
/// Key of the buttons at the comments: two for each, in the order of the notes.
pub const TURN_COMMENTS_KEY: &str = "workspace/turn-comments";
pub const TURN_COMMENT_SAVE_COMMAND: &str = "workspace.turn.comment.save";
pub const TURN_COMMENT_CANCEL_COMMAND: &str = "workspace.turn.comment.cancel";

/// What stands under a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnNote {
    Written {
        id: CommentId,
        text: String,
    },
    /// The one that is being written; `label` says about which line.
    Edited {
        label: String,
        text: String,
        is_new: bool,
    },
}

pub(crate) fn nodes_of(notes: &[TurnNote]) -> Vec<Node> {
    notes.iter().enumerate().map(|(at, note)| node(at, note)).collect()
}

/// The comment that is being written, by itself.
pub(crate) fn editor_of(note: &TurnNote) -> Node {
    node(0, note)
}

fn node(at: usize, note: &TurnNote) -> Node {
    let (label, text, is_new) = match note {
        TurnNote::Written { id: CommentId(id), text } => {
            let key = format!("{TURN_COMMENTS_KEY}-{id}");
            let button = |part: &str, icon, message: Message, press: usize| {
                IconButton::new(format!("{key}:{part}"), icon, message).sm().press((TURN_COMMENTS_KEY, press))
            };
            let buttons = nodes![
                button("edit", IconName::Pencil, Message::WorkspaceTurnCommentEdit, 2 * at),
                button("remove", IconName::Trash, Message::WorkspaceTurnCommentRemove, 2 * at + 1),
            ];
            return LineComment::written(key, text, buttons).into();
        }
        TurnNote::Edited { label, text, is_new } => (label, text, *is_new),
    };
    let field = TextArea::new(TURN_COMMENT_KEY, label.clone(), text.as_str())
        .rows(2)
        .placeholder(Message::WorkspaceTurnCommentPlaceholder);
    let confirm = if is_new { Message::WorkspaceTurnCommentConfirm } else { Message::WorkspaceTurnCommentSave };
    let buttons = nodes![
        Button::ghost("workspace/turn-comment-cancel", Message::WorkspaceTurnCommentCancel)
            .sm()
            .press(TURN_COMMENT_CANCEL_COMMAND),
        Button::primary("workspace/turn-comment-save", confirm)
            .sm()
            .blocked(text.trim().is_empty().then_some(Message::WorkspaceTurnCommentEmpty))
            .press(TURN_COMMENT_SAVE_COMMAND),
    ];
    LineComment::editor(TURN_COMMENT_EDITOR_KEY, field, buttons).into()
}

/// What a press at the comments asks for.
pub(crate) fn intent_action(notes: &[TurnNote], intent: UiIntent) -> Option<TurnAction> {
    let is_open = |note: &TurnNote| matches!(note, TurnNote::Edited { .. });
    match intent {
        UiIntent::Command(TURN_COMMENT_SAVE_COMMAND) if notes.iter().any(is_open) => Some(TurnAction::SaveComment),
        UiIntent::Command(TURN_COMMENT_CANCEL_COMMAND) if notes.iter().any(is_open) => Some(TurnAction::CancelComment),
        UiIntent::Choose { listbox: TURN_COMMENTS_KEY, index } => match notes.get(index / 2)? {
            TurnNote::Written { id, .. } if index % 2 == 0 => Some(TurnAction::EditComment(*id)),
            TurnNote::Written { id, .. } => Some(TurnAction::RemoveComment(*id)),
            TurnNote::Edited { .. } => None,
        },
        _ => None,
    }
}

/// A comment on `side` of the line in `row`, which is of the file `place` says as `turn` left it.
pub(crate) fn comment_on(row: &DiffRow, turn: &MessageId, place: &TurnPlace, side: ChangeSide) -> Option<TurnAction> {
    let line = match (row, side) {
        (DiffRow::Line(line), _) | (DiffRow::Pair(Some(line), _), ChangeSide::Old) => line,
        (DiffRow::Pair(_, Some(line)), ChangeSide::New) => line,
        _ => return None,
    };
    let TurnPlace { path, patch, .. } = place.clone();
    Some(TurnAction::Comment { turn: turn.clone(), path, patch, side, line: line.number? })
}
