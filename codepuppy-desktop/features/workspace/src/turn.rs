//! What the last turn of the chat changed: a head for every file, its lines when it is open.

use std::sync::Arc;

use codepuppy_ui::{Choice, DiffPress, DiffRow, Message, Node, UiIntent};

use crate::FeatureAction;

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
    pub files: usize,
    /// How many files, and how many lines came and went.
    pub summary: String,
    /// The two sides stand beside each other.
    pub split: bool,
    /// There is room for that.
    pub can_split: bool,
    /// Every file is open.
    pub all_open: bool,
    pub rows: Arc<[DiffRow]>,
    /// What each of `rows` is a row of.
    pub places: Arc<[TurnPlace]>,
}

/// The file a row belongs to, and the run of lines or the changed block it is part of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnPlace {
    pub path: Arc<str>,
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
    /// Go to the next changed block of the file, or to the one before.
    GoOn {
        path: Arc<str>,
        onwards: bool,
    },
}

pub(crate) fn view(turn: &TurnState) -> Vec<Node> {
    let says = |title: Message, next: Message| {
        vec![
            Node::Notice { key: "workspace/turn-state", message: title.key() },
            Node::Notice { key: "workspace/turn-next", message: next.key() },
        ]
    };
    let shown = match turn {
        TurnState::Reading => {
            return vec![Node::Notice { key: "workspace/turn-state", message: Message::CommonLoading.key() }];
        }
        TurnState::NoRepository => {
            return says(Message::WorkspaceTurnNoRepository, Message::WorkspaceTurnNoRepositoryNext);
        }
        TurnState::Clean => return says(Message::WorkspaceTurnClean, Message::WorkspaceTurnCleanNext),
        TurnState::Failed => {
            return vec![
                Node::Alert { key: "workspace/turn-state", message: Message::WorkspaceTurnFailed.key() },
                Node::Button {
                    key: "workspace/turn-read",
                    message: Message::WorkspacePreviewReload.key(),
                    command: TURN_READ_COMMAND,
                    enabled: true,
                },
            ];
        }
        TurnState::Changed(shown) => shown,
    };
    let layout = |key, message: Message, split: bool| {
        Choice::message(key, message.key(), shown.split == split, !split || shown.can_split)
    };
    let all = if shown.all_open { Message::WorkspaceTurnCollapseAll } else { Message::WorkspaceTurnExpandAll };
    let head = vec![
        Node::Text { key: "workspace/turn-summary", text: shown.summary.clone() },
        Node::Tabs {
            key: TURN_LAYOUT_KEY,
            label_message: Message::WorkspaceTurnLayout.key(),
            tabs: vec![
                layout("workspace/turn-unified", Message::WorkspaceTurnUnified, false),
                layout("workspace/turn-split", Message::WorkspaceTurnSplit, true),
            ],
        },
        Node::Button { key: "workspace/turn-all", message: all.key(), command: TURN_ALL_COMMAND, enabled: true },
    ];
    vec![
        Node::Row { key: "workspace/turn-head", children: head },
        Node::Diff { key: TURN_KEY, label_message: Message::WorkspaceTurnLabel.key(), rows: Arc::clone(&shown.rows) },
    ]
}

/// What a press on [`view`] asks for.
pub(crate) fn intent_action(turn: &TurnState, intent: UiIntent) -> Option<FeatureAction> {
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
            let (shown, TurnPlace { path, segment }) = (shown.rows.get(row)?, shown.places.get(row)?);
            let path = Arc::clone(path);
            match (shown, press) {
                (DiffRow::File(_), DiffPress::Open) => TurnAction::ToggleFile { path },
                (DiffRow::File(file), DiffPress::Whole) if file.whole => {
                    return Some(FeatureAction::OpenFile { path: path.to_string() });
                }
                (DiffRow::Fold { opens: true, .. }, DiffPress::Open) => {
                    TurnAction::Unfold { path, segment: (*segment)? }
                }
                (DiffRow::Blocks { at, .. }, DiffPress::PreviousBlock) if *at > 0 => {
                    TurnAction::GoOn { path, onwards: false }
                }
                (DiffRow::Blocks { at, count }, DiffPress::NextBlock) if at + 1 < *count => {
                    TurnAction::GoOn { path, onwards: true }
                }
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(FeatureAction::Review(action))
}
