//! What changed: in the last turn of the chat, or everything git says of the folder with what can be done about
//! it.

use std::sync::Arc;

use codepuppy_ui::components::{Button, IconButton, InlineNotice, Menu, MenuItem, RailEmpty, RailPage};
use codepuppy_ui::{ActionListButton, DiffLine, DiffLineTint, DiffRow, IconName, Message, Node, Tone, nodes};

use crate::{
    CHANGES_KEY, ChangeAction, ChangedFileView, ChangesState, DiffLineKind, FeatureAction, HUNKS_KEY, REVIEW_MENU_KEY,
    REVIEW_SHOWN_KEY, ReviewShown, UnifiedDiffHunkView, ViewProps, turn,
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

/// Whether the page only says that there is nothing, which takes the height of the page.
pub(crate) fn is_empty(props: &ViewProps) -> bool {
    match props.review_shown {
        ReviewShown::Turn => props.loose_comment.is_none() && turn::is_empty(&props.turn),
        ReviewShown::All => props.changes == ChangesState::Listed(Vec::new()),
    }
}

pub(crate) fn view(props: &ViewProps) -> Vec<Node> {
    match props.review_shown {
        ReviewShown::Turn => turn::view(&props.turn, props.loose_comment.as_ref()),
        ReviewShown::All => changes(props),
    }
}

/// What the button at `index` of the changed files asks for.
pub(crate) fn change_at(props: &ViewProps, index: usize) -> Option<FeatureAction> {
    let width = CHANGE_BUTTONS.len();
    let change = props.changes.listed().get(index / width)?;
    let action = ChangeAction::ALL.get(index % width).copied()?;
    Some(FeatureAction::Change { path: change.path.clone(), seen: change.seen.clone(), action })
}

fn change_entry(change: &ChangedFileView) -> String {
    let counts = change.additions.map(|additions| format!("  +{additions} −{}", change.deletions)).unwrap_or_default();
    format!("{} {}{counts}", change.kind.letter(), change.path)
}

/// The lines `hunks` begin with, before and after: what stands in `@@ -12,7 +12,9 @@`.
fn begins(header: &str) -> Option<[u32; 2]> {
    let mut sides = header.strip_prefix("@@ -")?.split(" +");
    let mut number = || sides.next()?.split([',', ' ']).next()?.parse().ok();
    Some([number()?, number()?])
}

/// The lines of a change with their numbers, and how many there are between them that did not change.
pub(crate) fn rows(hunks: &[UnifiedDiffHunkView]) -> Arc<[DiffRow]> {
    let mut rows = Vec::new();
    let [mut old, mut new] = [1_u32; 2];
    for hunk in hunks {
        let [from_old, from_new] = begins(&hunk.header).unwrap_or([old, new]);
        let count = from_new.saturating_sub(new) as usize;
        if count > 0 {
            rows.push(DiffRow::Fold { count, opens: false });
        }
        [old, new] = [from_old, from_new];
        for line in &hunk.lines {
            let (kind, number) = match line.kind {
                DiffLineKind::Context => (DiffLineTint::Same, new),
                DiffLineKind::Added => (DiffLineTint::Added, new),
                DiffLineKind::Removed => (DiffLineTint::Removed, old),
            };
            old += u32::from(line.kind != DiffLineKind::Added);
            new += u32::from(line.kind != DiffLineKind::Removed);
            rows.push(DiffRow::Line(DiffLine { kind, number: Some(number), text: Arc::from(&*line.text) }));
        }
    }
    rows.into()
}

fn changes(props: &ViewProps) -> Vec<Node> {
    let changes = match &props.changes {
        ChangesState::Unasked => return Vec::new(),
        ChangesState::Failed(why) => {
            let all = ReviewShown::ALL.iter().position(|shown| *shown == ReviewShown::All).unwrap_or_default();
            let again = Button::new("workspace/changes-read", Message::CommonRetry).sm().press((REVIEW_SHOWN_KEY, all));
            let said = InlineNotice::new("workspace/changes-failed", Tone::Danger, *why);
            return nodes![said.actions(nodes![again])];
        }
        ChangesState::Listed(changes) => changes,
    };
    if changes.is_empty() {
        return nodes![RailEmpty::new("workspace/changes-none", RailPage::Changes, Message::WorkspaceReviewNone)];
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
    if shows_selected && (!props.hunks.is_empty() || props.omitted_diff_lines > 0) {
        if !props.hunks.is_empty() {
            let label_message = Message::WorkspaceDiffLabel.key();
            nodes.push(Node::Diff { key: HUNKS_KEY, label_message, rows: rows(&props.hunks), notes: None });
        }
        if props.omitted_diff_lines > 0 {
            nodes.push(
                InlineNotice::new("workspace/hunks-omitted", Tone::Warning, format!("… +{}", props.omitted_diff_lines))
                    .title(Message::WorkspaceDiffOmitted)
                    .into(),
            );
        }
    }
    nodes
}
