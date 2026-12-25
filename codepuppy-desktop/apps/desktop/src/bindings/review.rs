//! Review binding: what the last turn of a chat changed, row by row. The workspace domain decides what is
//! shown; this binding only puts it into the rows the page draws.

use std::sync::Arc;

use codepuppy_ui::{DiffFile, DiffLine, DiffLineTint, DiffRow, I18nCatalog, Message, diff_count};
use codepuppy_workspace::{GitChangeKind, GitLineKind, ReviewFile, ReviewLine, ReviewShown, ReviewView};
use feature_workspace::{TurnChangesView, TurnPlace};

/// `files` as `view` has them, in `catalog`'s words. `has_room` says whether two sides fit.
pub fn changes(files: &[ReviewFile], view: &ReviewView, has_room: bool, catalog: &I18nCatalog) -> TurnChangesView {
    let count = |of: fn(&ReviewFile) -> u32| files.iter().map(of).fold(0, u32::saturating_add);
    let paths: Vec<Arc<str>> = files.iter().map(|file| Arc::from(file.path.as_str())).collect();
    let (rows, places): (Vec<DiffRow>, Vec<TurnPlace>) = view
        .rows(files, has_room)
        .into_iter()
        .filter_map(|row| {
            let place = TurnPlace { path: Arc::clone(paths.get(row.file)?), segment: row.segment };
            Some((shown(&row.shown, view), place))
        })
        .unzip();
    TurnChangesView {
        files: files.len(),
        summary: format!(
            "{} · {}",
            catalog.text(Message::WorkspaceTurnFiles).replace("{count}", &files.len().to_string()),
            diff_count(count(|file| file.additions), count(|file| file.deletions)),
        ),
        split: view.split && has_room,
        can_split: has_room,
        all_open: view.is_all_open(files),
        rows: rows.into(),
        places: places.into(),
    }
}

/// What became of a file, in one word.
pub const fn kind_message(kind: GitChangeKind) -> Message {
    match kind {
        GitChangeKind::Added => Message::WorkspaceTurnAdded,
        GitChangeKind::Modified => Message::WorkspaceTurnModified,
        GitChangeKind::Deleted => Message::WorkspaceTurnDeleted,
    }
}

fn shown(row: &ReviewShown<'_>, view: &ReviewView) -> DiffRow {
    match row {
        ReviewShown::File(file) => {
            let (folder, name) = file.path.split_at(file.path.rfind('/').map_or(0, |at| at + 1));
            DiffRow::File(DiffFile {
                folder: Arc::from(folder),
                name: Arc::from(name),
                // That lines changed is said by their counts.
                kind: (file.kind != GitChangeKind::Modified).then(|| kind_message(file.kind).key()),
                additions: file.additions,
                deletions: file.deletions,
                open: view.is_open(file),
                whole: file.kind != GitChangeKind::Deleted && !file.outside,
            })
        }
        ReviewShown::Blocks { at, count } => DiffRow::Blocks { at: *at, count: *count },
        ReviewShown::Line(line) => DiffRow::Line(diff_line(line, line.new.or(line.old))),
        ReviewShown::Pair(old, new) => {
            DiffRow::Pair(old.map(|line| diff_line(line, line.old)), new.map(|line| diff_line(line, line.new)))
        }
        ReviewShown::Fold { count, opens } => DiffRow::Fold { count: *count, opens: *opens },
        ReviewShown::TooLarge => DiffRow::Note { message: Message::WorkspaceTurnTooLarge.key() },
        ReviewShown::NoText => DiffRow::Note { message: Message::WorkspaceTurnNoText.key() },
    }
}

fn diff_line(line: &ReviewLine, number: Option<u32>) -> DiffLine {
    let kind = match line.kind {
        GitLineKind::Context => DiffLineTint::Same,
        GitLineKind::Added => DiffLineTint::Added,
        GitLineKind::Removed => DiffLineTint::Removed,
    };
    DiffLine { kind, number, text: Arc::clone(&line.text) }
}
