//! What changed: in the last turn of the chat, or everything git says of the folder with what can be done about
//! it.

use codepuppy_ui::components::{EmptyState, IconButton, Menu, MenuItem};
use codepuppy_ui::{ActionListButton, IconName, Message, Node};

use crate::{
    CHANGES_KEY, ChangeAction, ChangedFileView, DiffLineKind, DiffLineView, FeatureAction, HUNKS_KEY, REVIEW_MENU_KEY,
    REVIEW_SHOWN_KEY, ReviewShown, ViewProps, turn,
};

/// The buttons every changed file carries, in [`ChangeAction`] order.
const CHANGE_BUTTONS: [ActionListButton; 3] = [
    ActionListButton { part: "open", message: Message::WorkspaceDiffOpen.key() },
    ActionListButton { part: "stage", message: Message::WorkspaceDiffStage.key() },
    ActionListButton { part: "revert", message: Message::WorkspaceDiffRevert.key() },
];

/// Which changes are shown.
pub(crate) fn menu(props: &ViewProps) -> Node {
    let item = |(index, shown): (usize, ReviewShown)| {
        MenuItem::new(shown.message()).on(shown == props.review_shown).press((REVIEW_SHOWN_KEY, index))
    };
    let button = IconButton::new(REVIEW_MENU_KEY, IconName::More, Message::WorkspaceReviewShown);
    Menu::new(button).items(ReviewShown::ALL.into_iter().enumerate().map(item)).into()
}

pub(crate) fn view(props: &ViewProps) -> Vec<Node> {
    match props.review_shown {
        ReviewShown::Turn => turn::view(&props.turn),
        ReviewShown::All => changes(props),
    }
}

/// What the button at `index` of the changed files asks for.
pub(crate) fn change_at(props: &ViewProps, index: usize) -> Option<FeatureAction> {
    let width = CHANGE_BUTTONS.len();
    let change = props.changes.as_ref()?.get(index / width)?;
    let action = ChangeAction::ALL.get(index % width).copied()?;
    Some(FeatureAction::Change { path: change.path.clone(), action })
}

fn change_entry(change: &ChangedFileView) -> String {
    format!("{} {}  +{} −{}", change.kind.letter(), change.path, change.additions, change.deletions)
}

pub(crate) fn diff_line(line: &DiffLineView) -> String {
    let prefix = match line.kind {
        DiffLineKind::Context => ' ',
        DiffLineKind::Added => '+',
        DiffLineKind::Removed => '-',
    };
    format!("{prefix}{}", line.text)
}

fn changes(props: &ViewProps) -> Vec<Node> {
    // What git says is not known yet, or git gave no answer: the window said why.
    let Some(changes) = &props.changes else { return Vec::new() };
    if changes.is_empty() {
        let none = EmptyState::new("workspace/changes-none", Message::WorkspaceReviewNone).icon(IconName::Check);
        return vec![none.into()];
    }
    let mut nodes = vec![Node::ActionList {
        key: CHANGES_KEY,
        label_message: Message::WorkspaceDiffLabel.key(),
        buttons: CHANGE_BUTTONS.to_vec(),
        entries: changes.iter().map(change_entry).collect(),
        enabled: true,
    }];
    let shows_selected =
        props.selected_change.as_ref().is_some_and(|path| changes.iter().any(|change| &change.path == path));
    if shows_selected && !props.hunks.is_empty() {
        let entries = props
            .hunks
            .iter()
            .flat_map(|hunk| std::iter::once(hunk.header.clone()).chain(hunk.lines.iter().map(diff_line)))
            .collect();
        nodes.push(Node::ActionList {
            key: HUNKS_KEY,
            label_message: Message::WorkspaceDiffLabel.key(),
            buttons: Vec::new(),
            entries,
            enabled: false,
        });
    }
    nodes
}
