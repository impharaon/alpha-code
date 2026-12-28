//! What the last turn of the chat changed: a head for every file, its lines when it is open.

use std::sync::Arc;

use codepuppy_contracts::entities::MessageId;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{ChangeSide, CommentId};
use codepuppy_ui::components::{Button, ChangesHead, InlineNotice, RailEmpty, RailPage, Skeleton};
use codepuppy_ui::{DiffPress, DiffRow, Message, Node, Tone, UiIntent, nodes};

use crate::FeatureAction;
use crate::comments::{self, TurnNote};

/// Key of the changed files and their lines.
pub const TURN_KEY: &str = "workspace/turn-rows";
/// Key of the choice between lines under each other and side by side.
pub const TURN_LAYOUT_KEY: &str = "workspace/turn-layout";
pub const TURN_ALL_COMMAND: &str = "workspace.turn.all";
pub const TURN_READ_COMMAND: &str = "workspace.turn.read";

/// What is known of the changes of the last turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TurnState {
    #[default]
    Reading,
    /// The folder is under no version control, so nothing is ever compared.
    NoRepository,
    Clean,
    Failed,
    Changed(TurnChangesView),
}

impl TurnState {
    /// How many files it changed, if any.
    pub(crate) const fn changed_files(&self) -> Option<usize> {
        match self {
            Self::Changed(changes) => Some(changes.files),
            Self::Reading | Self::NoRepository | Self::Clean | Self::Failed => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnChangesView {
    /// The message that opened the turn.
    pub turn: Option<MessageId>,
    pub files: usize,
    /// How many lines came, and how many went.
    pub additions: u32,
    pub deletions: u32,
    /// The two sides stand beside each other.
    pub split: bool,
    /// There is room for that.
    pub can_split: bool,
    /// Every file is open.
    pub all_open: bool,
    pub rows: Arc<[DiffRow]>,
    /// What each of `rows` is a row of.
    pub places: Arc<[TurnPlace]>,
    /// What the rows say is written under the lines.
    pub notes: Vec<TurnNote>,
}

/// The file a row belongs to, and the run of lines or the changed block it is part of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnPlace {
    pub path: Arc<str>,
    /// What became of the file, by its patch.
    pub patch: Sha256Digest,
    pub segment: Option<usize>,
}

/// How the user reads the changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnAction {
    /// Read them again after that failed.
    Read,
    /// Put the two sides beside each other, or the lines under each other.
    Split(bool),
    /// Open every file, or close them all.
    ToggleAll,
    ToggleFile {
        path: Arc<str>,
    },
    /// Show more of an unchanged run.
    Unfold {
        path: Arc<str>,
        segment: usize,
    },
    /// Go to the next changed block of the file, or to the one before. At an end that is the one it is at.
    GoOn {
        path: Arc<str>,
        onwards: bool,
    },
    /// Write about the line with this number of the file as this turn left it with this patch.
    Comment {
        turn: MessageId,
        path: Arc<str>,
        patch: Sha256Digest,
        side: ChangeSide,
        line: u32,
    },
    EditComment(CommentId),
    RemoveComment(CommentId),
    /// What is being written is a comment now.
    SaveComment,
    /// Give up what is being written.
    CancelComment,
}

/// Whether the page has the height of the rail: it says that there is nothing.
pub(crate) const fn is_empty(turn: &TurnState) -> bool {
    matches!(turn, TurnState::Clean | TurnState::NoRepository)
}

/// The page; `loose` is the comment that is being written about a line it does not have, which stands before all else.
pub(crate) fn view(turn: &TurnState, loose: Option<&TurnNote>) -> Vec<Node> {
    loose.map(comments::editor_of).into_iter().chain(changes_of(turn)).collect()
}

fn changes_of(turn: &TurnState) -> Vec<Node> {
    let says = |page, title: Message, next: Message| {
        nodes![RailEmpty::new("workspace/turn-state", page, title).description(next)]
    };
    let shown = match turn {
        TurnState::Reading => return nodes![Skeleton::new("workspace/turn-state").lines(6)],
        TurnState::NoRepository => {
            let next = Message::WorkspaceTurnNoRepositoryNext;
            return says(RailPage::NoRepository, Message::WorkspaceTurnNoRepository, next);
        }
        TurnState::Clean => {
            return says(RailPage::Changes, Message::WorkspaceTurnClean, Message::WorkspaceTurnCleanNext);
        }
        TurnState::Failed => {
            let again = Button::new("workspace/turn-read", Message::CommonRetry).sm().press(TURN_READ_COMMAND);
            let said = InlineNotice::new("workspace/turn-state", Tone::Danger, Message::WorkspaceTurnFailed);
            return nodes![said.actions(nodes![again])];
        }
        TurnState::Changed(shown) => shown,
    };
    let head = ChangesHead::new("workspace/turn-head", shown.files, shown.additions, shown.deletions)
        .sides(TURN_LAYOUT_KEY, shown.split, shown.can_split)
        .all(TURN_ALL_COMMAND, shown.all_open);
    let rows = Arc::clone(&shown.rows);
    let notes = Some(comments::nodes_of(&shown.notes));
    nodes![head, Node::Diff { key: TURN_KEY, label_message: Message::WorkspaceTurnLabel.key(), rows, notes }]
}

/// What a press on [`view`] asks for.
pub(crate) fn intent_action(turn: &TurnState, loose: Option<&TurnNote>, intent: UiIntent) -> Option<FeatureAction> {
    if let Some(action) = loose.and_then(|note| comments::intent_action(std::slice::from_ref(note), intent)) {
        return Some(FeatureAction::Review(action));
    }
    let shown = match (turn, intent) {
        (TurnState::Failed, UiIntent::Command(TURN_READ_COMMAND)) => {
            return Some(FeatureAction::Review(TurnAction::Read));
        }
        (TurnState::Changed(shown), _) => shown,
        _ => return None,
    };
    let action = match intent {
        UiIntent::Command(TURN_ALL_COMMAND) => TurnAction::ToggleAll,
        UiIntent::Choose { listbox: TURN_LAYOUT_KEY, index } if index == 0 || shown.can_split => {
            TurnAction::Split(index == 1)
        }
        UiIntent::Diff { diff: TURN_KEY, row, press } => {
            let (turn, shown, place) = (&shown.turn, shown.rows.get(row)?, shown.places.get(row)?);
            let path = Arc::clone(&place.path);
            match (shown, press) {
                (DiffRow::File(_), DiffPress::Open) => TurnAction::ToggleFile { path },
                (DiffRow::File(file), DiffPress::Whole) if file.whole => {
                    return Some(FeatureAction::OpenFile { path: path.to_string() });
                }
                (DiffRow::Fold { opens: true, .. }, DiffPress::Open) => {
                    TurnAction::Unfold { path, segment: place.segment? }
                }
                (DiffRow::Blocks { .. }, DiffPress::PreviousBlock) => TurnAction::GoOn { path, onwards: false },
                (DiffRow::Blocks { .. }, DiffPress::NextBlock) => TurnAction::GoOn { path, onwards: true },
                (row, DiffPress::Comment(side)) => comments::comment_on(row, turn.as_ref()?, place, side)?,
                _ => return None,
            }
        }
        _ => comments::intent_action(&shown.notes, intent)?,
    };
    Some(FeatureAction::Review(action))
}
