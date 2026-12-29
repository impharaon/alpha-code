//! Workspace binding: the workspace page and its preview pane. The workspace and preview domains
//! own the files, leases and panes; this binding only projects them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use codepuppy_contracts::entities::{CanonicalDirectory, PreviewResourceRef};
use codepuppy_contracts::primitives::LeaseId;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_preview::{ConnectorView, ViewFailure, ViewStage};
use codepuppy_session::tool_display::sanitize;
use codepuppy_ui::{I18nCatalog, Locale, Message};
use codepuppy_workspace::{
    ChangedPart, DomainError, DraftKey, FileError, FileFailure, FileRecoveryAction, FileVersion, GitChange,
    GitChangeKind, GitError, GitHunk, GitLineKind, IdentityError, KeptAs, KeptVersion, LineChange, SaveState, TreeRow,
    TreeRowKind, TypedLine, WindowWork, missing_unsaved_entries,
};
use feature_workspace::{
    AutoSaveStatus, ChangeKind, ChangedFileView, ChangesState, DiffLineKind, DiffLineView, DraftProblemView, DraftStep,
    DraftView, FileNodeKind, FileTreeItemView, FilesState, PreviewFormat, UnifiedDiffHunkView,
};

use crate::application::{FolderLook, WorkspaceFacts, WorkspaceWindow};

/// Why something of an open folder did not work, in words that name what to do next.
pub const fn error_message(error: &DomainError) -> Message {
    match error {
        DomainError::File(error) => file_message(*error),
        DomainError::NotListed(FileFailure::NoPermission)
        | DomainError::Identity(IdentityError::Unresolvable(StorageFailure::PermissionDenied)) => {
            Message::WorkspaceAuthorizationRequired
        }
        DomainError::NotListed(FileFailure::Full | FileFailure::Device | FileFailure::Changed) => {
            Message::WorkspaceDiskFailed
        }
        DomainError::NotListed(FileFailure::Missing | FileFailure::Outside | FileFailure::NotAFile)
        | DomainError::Identity(_) => Message::WorkspaceFolderMissing,
        DomainError::Git(GitError::Missing) => Message::WorkspaceGitMissing,
        DomainError::Git(GitError::TimedOut) => Message::WorkspaceGitTimedOut,
        DomainError::Git(GitError::TooLarge) => Message::WorkspaceGitTooLarge,
        DomainError::Git(GitError::Changed) => Message::WorkspaceGitChanged,
        DomainError::Git(GitError::NoRepository | GitError::Outside | GitError::Refused | GitError::NotRun(_)) => {
            Message::WorkspaceGitRefused
        }
        DomainError::TerminalNotStarted => Message::WorkspaceTerminalNotStarted,
        DomainError::UnknownLease | DomainError::StaleLease => Message::WorkspaceTerminalEnded,
        DomainError::ReleaseFailed => Message::WorkspaceTerminalLeftRunning,
        DomainError::NotOpen
        | DomainError::NotAttached
        | DomainError::DuplicateLease
        | DomainError::ForeignLeaseOwner => Message::AppItemChanged,
    }
}

const fn file_message(error: FileError) -> Message {
    match error {
        FileError::Protected => Message::WorkspaceFileProtected,
        FileError::NotInFolder => Message::WorkspaceFileOutside,
        FileError::NoText => Message::WorkspaceFileNoText,
        FileError::ChangedOutside => Message::WorkspaceFileChangedOutside,
        FileError::Gone => Message::WorkspaceFileGone,
        FileError::FolderGone => Message::WorkspaceFolderMissing,
        FileError::NoPermission => Message::WorkspaceFileNoPermission,
        FileError::Full => Message::WorkspaceDiskFull,
        FileError::Device => Message::WorkspaceDiskFailed,
        FileError::Unconfirmed => Message::WorkspaceFileUnconfirmed,
    }
}

/// Why an edit is not in its file, with the button of the way out its domain names.
const fn draft_problem(error: FileError) -> DraftProblemView {
    let step = match error.recovery() {
        FileRecoveryAction::CompareVersions => DraftStep::Overwrite,
        FileRecoveryAction::WriteAnew => DraftStep::Recreate,
        FileRecoveryAction::LookUpSave => DraftStep::LookUp,
        FileRecoveryAction::RetryKeepEdit => DraftStep::Save,
        FileRecoveryAction::ChooseAnotherFile => DraftStep::Elsewhere,
    };
    DraftProblemView { message: file_message(error), step }
}

const fn preview_format(kind: &codepuppy_preview::ContentKind) -> feature_workspace::PreviewFormat {
    use codepuppy_preview::{ContentKind, OfficeFormat};
    use feature_workspace::{OfficeKindView, PreviewFormat};
    match kind {
        ContentKind::PlainCodeOrDiff => PreviewFormat::Code,
        ContentKind::MarkdownDoc => PreviewFormat::Markdown,
        ContentKind::ImageMedia => PreviewFormat::Image,
        ContentKind::OfficeDocument { format: OfficeFormat::Docx } => PreviewFormat::Office(OfficeKindView::Docx),
        ContentKind::OfficeDocument { format: OfficeFormat::Xlsx } => PreviewFormat::Office(OfficeKindView::Xlsx),
        ContentKind::OfficeDocument { format: OfficeFormat::Pptx } => PreviewFormat::Office(OfficeKindView::Pptx),
        ContentKind::OfficeDocument { format: OfficeFormat::Pdf } => PreviewFormat::Office(OfficeKindView::Pdf),
        ContentKind::Recording { format } if format.is_film() => PreviewFormat::Film,
        ContentKind::Recording { .. } => PreviewFormat::Sound,
        ContentKind::SandboxedHtml | ContentKind::RichBlock { .. } => PreviewFormat::HtmlSandbox,
        ContentKind::McpInteractiveApp => PreviewFormat::McpApp,
    }
}

fn document_body(rendition: &codepuppy_preview::OfficeRendition) -> feature_workspace::PreviewBodyView {
    use codepuppy_preview::OfficeAdvisory;
    let page = |page: &codepuppy_preview::RenderedPage| feature_workspace::DocumentPageView {
        title: page.title.clone(),
        text: page.text.clone(),
    };
    let is_cut = |advisory: &OfficeAdvisory| {
        matches!(advisory, OfficeAdvisory::PagesTruncated { .. } | OfficeAdvisory::TextOmitted)
    };
    feature_workspace::PreviewBodyView::Document {
        pages: rendition.pages.iter().map(page).collect(),
        more: rendition.advisories.iter().any(is_cut),
        instead: rendition.advisories.contains(&OfficeAdvisory::LayoutFailed),
    }
}

fn picture_view(picture: &codepuppy_preview::PictureState) -> feature_workspace::PictureView {
    use codepuppy_preview::PictureState;
    use feature_workspace::PictureView;
    match picture {
        PictureState::NotDecoded => PictureView::None,
        PictureState::Decoding(_) => PictureView::Decoding,
        PictureState::Drawn(picture) => {
            PictureView::Drawn { width: picture.width, height: picture.height, rgba: picture.rgba.clone() }
        }
        PictureState::Unreadable => PictureView::Unreadable,
    }
}

/// How large what the native view shows stands there. An application in it has no size to change, and neither
/// has a player.
fn zoom_view(pane: &codepuppy_preview::PaneSnapshot) -> Option<feature_workspace::ZoomView> {
    use codepuppy_preview::{NativeTarget, PageFormat, PageZoom, PreviewBody, PreviewStatus};
    let PreviewStatus::Ready(ready) = &pane.status else { return None };
    let is_document = match &ready.body {
        PreviewBody::Web { target: NativeTarget::Document { format, .. }, .. } => {
            !matches!(format, Some(PageFormat::Media(_)))
        }
        _ => false,
    };
    is_document.then(|| feature_workspace::ZoomView {
        percent: match pane.zoom {
            PageZoom::FitWidth => None,
            PageZoom::Percent(percent) => Some(percent),
        },
        can_shrink: pane.zoom.smaller().is_some(),
        can_grow: pane.zoom.larger().is_some(),
    })
}

/// How the words of a text stand on the page.
fn laid_out(laid: &codepuppy_preview::TextLayout) -> feature_workspace::TextLaid {
    use codepuppy_preview::{JsonLine, JsonValue, TextLayout};
    use codepuppy_ui::components::{JsonRow, JsonWords};
    use feature_workspace::TextLaid;
    let row = |JsonLine { depth, key, value }: &JsonLine| JsonRow {
        depth: *depth,
        name: key.clone(),
        value: match value {
            JsonValue::Object { count } => JsonWords::Object(*count),
            JsonValue::List { count } => JsonWords::List(*count),
            JsonValue::Text { words, more } => JsonWords::Text { words: words.clone(), more: *more },
            JsonValue::Number(number) => JsonWords::Number(number.clone()),
            JsonValue::Bool(is_so) => JsonWords::Word(if *is_so { "true" } else { "false" }),
            JsonValue::Null => JsonWords::Word("null"),
        },
    };
    match laid {
        TextLayout::Lines => TextLaid::Lines,
        TextLayout::Table(table) => {
            TextLaid::Table { rows: Arc::clone(&table.rows), more: table.more, more_columns: table.more_columns }
        }
        TextLayout::Tree(tree) => TextLaid::Tree { rows: tree.lines.iter().map(row).collect(), more: tree.more },
        TextLayout::NoJson => TextLaid::NoJson,
    }
}

/// The preview pane of one window, from the preview domain's pane.
pub fn preview_pane(pane: Option<&codepuppy_preview::PaneSnapshot>) -> feature_workspace::PreviewPaneView {
    use codepuppy_preview::{IntegrityStatus, PreviewBody, PreviewFailure, PreviewStatus};
    use feature_workspace::{IntegrityBadge, PreviewBodyView, PreviewPaneState, PreviewPaneView};
    let Some(pane) = pane else { return PreviewPaneView::default() };
    let file = pane.current().and_then(|entry| match &entry.resource {
        PreviewResourceRef::WorkspaceFile { relative_path, .. } => Some(relative_path.clone()),
        _ => None,
    });
    let answer = pane.current().and_then(|entry| match &entry.resource {
        PreviewResourceRef::AnswerBlock { info, .. } => Some(codepuppy_preview::answer_language(info)),
        _ => None,
    });
    let state = match &pane.status {
        PreviewStatus::Empty => PreviewPaneState::Empty,
        PreviewStatus::Loading { kind, progress, .. } => {
            let read = (progress.received_bytes > 0).then_some((progress.received_bytes, progress.total_bytes));
            PreviewPaneState::Loading { format: Some(preview_format(kind)), read }
        }
        PreviewStatus::Converting { format, .. } => PreviewPaneState::Loading {
            format: Some(preview_format(&codepuppy_preview::ContentKind::OfficeDocument { format: *format })),
            read: None,
        },
        PreviewStatus::Ready(ready) => PreviewPaneState::Ready {
            format: preview_format(&ready.kind),
            integrity: ready.content.as_ref().map(|content| match content.status {
                IntegrityStatus::Verified => IntegrityBadge::Verified,
                IntegrityStatus::Unverified => IntegrityBadge::Unverified,
            }),
            body: match &ready.body {
                PreviewBody::Text { text, truncated, laid } => {
                    PreviewBodyView::Text { text: Arc::clone(text), more: *truncated, laid: laid_out(laid) }
                }
                PreviewBody::Office(rendition) => document_body(rendition),
                PreviewBody::Image { summary, picture } => PreviewBodyView::Image(feature_workspace::ImageView {
                    media_type: summary.media_type,
                    size: summary.size,
                    bytes: ready.content.map(|content| content.byte_len).unwrap_or_default(),
                    words: summary.words.clone(),
                    more: summary.truncated,
                    picture: picture_view(picture),
                }),
                PreviewBody::Web { .. } => PreviewBodyView::NativeSurface,
            },
        },
        PreviewStatus::BlockedNotAuthorised => PreviewPaneState::NotAuthorised,
        PreviewStatus::IntegrityMismatch => PreviewPaneState::IntegrityMismatch,
        PreviewStatus::Unsupported => PreviewPaneState::Unsupported,
        PreviewStatus::Failed(PreviewFailure::TooLarge) => PreviewPaneState::TooLarge,
        PreviewStatus::Failed(PreviewFailure::Gone) => PreviewPaneState::Gone,
        PreviewStatus::Failed(PreviewFailure::NoPermission) => PreviewPaneState::NoPermission,
        PreviewStatus::Failed(PreviewFailure::ConversionFailed) => PreviewPaneState::NotConverted,
        PreviewStatus::Failed(PreviewFailure::FetchFailed | PreviewFailure::Cancelled) => PreviewPaneState::Failed,
    };
    PreviewPaneView {
        can_back: pane.can_go_back(),
        can_forward: pane.can_go_forward(),
        file,
        answer,
        given: None,
        view: None,
        zoom: zoom_view(pane),
        laying_out: pane.laying_out.is_some(),
        state,
    }
}

/// Puts how far the `view` of a connector is in its place.
pub fn show_connector_view(pane: &mut feature_workspace::PreviewPaneView, view: &ConnectorView) {
    use feature_workspace::{ConnectorViewFacts, PreviewPaneState, ViewProblem};
    let title = view.title().map(|title| sanitize(title, MAX_VIEW_TITLE)).filter(|title| !title.is_empty());
    pane.view = Some(ConnectorViewFacts { title, was_blocked: view.was_blocked() });
    pane.state = match view.stage() {
        ViewStage::Open => return,
        ViewStage::Opening => PreviewPaneState::Loading { format: Some(PreviewFormat::McpApp), read: None },
        ViewStage::Failed(why) => PreviewPaneState::NoView(match why {
            ViewFailure::NoView => ViewProblem::Invalid,
            ViewFailure::Disconnected => ViewProblem::Disconnected,
            ViewFailure::NotOfTheChat => ViewProblem::Denied,
            ViewFailure::NotDrawn => ViewProblem::NotDrawn,
        }),
    };
}

/// The most characters a tab has of what a connector calls its view.
const MAX_VIEW_TITLE: usize = 80;

/// The rows a look into the folders `asked` found, as the page holds them, with the paths of those that are
/// `protected`, and what became of each folder.
pub fn tree_items(
    rows: Vec<TreeRow>,
    protected: &BTreeSet<String>,
    asked: BTreeSet<String>,
) -> (Vec<FileTreeItemView>, BTreeMap<String, FolderLook>) {
    // A folder that is not among the rows is gone: nothing was found of it.
    let is_there = |folder: &str| {
        let has_row = |row: &TreeRow| row.kind == TreeRowKind::Folder && row.path == folder;
        let is_closed = |row: &TreeRow| row.kind == TreeRowKind::Unreadable && folder_of(&row.path) == folder;
        (folder.is_empty() || rows.iter().any(has_row)) && !rows.iter().any(is_closed)
    };
    let looks = asked.into_iter().map(|folder| {
        let look = if is_there(&folder) { FolderLook::Read } else { FolderLook::Unreadable };
        (folder, look)
    });
    let looks = looks.collect();
    let item = |row: TreeRow| {
        let (name, kind) = match row.kind {
            TreeRowKind::Folder => (row.name, FileNodeKind::Folder),
            TreeRowKind::File => (row.name, FileNodeKind::File),
            TreeRowKind::Omitted { count, more } => (format!("… +{count}"), FileNodeKind::Omitted { more }),
            TreeRowKind::Unreadable => return None,
        };
        let protected = protected.contains(&row.path);
        Some(FileTreeItemView { path: row.path, name, kind, dirty: false, protected })
    };
    (rows.into_iter().filter_map(item).collect(), looks)
}

/// The folder a row of this path lies in; the row of what is not listed lies in the one it names.
fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// What a window sees that lists the files of `folder`: a look also holds what other windows opened.
fn files_in(facts: &WorkspaceFacts, folder: &str) -> FilesState {
    match facts.folders.get(folder) {
        None | Some(FolderLook::Asked) => FilesState::Reading,
        Some(FolderLook::Unreadable) => FilesState::Failed,
        Some(FolderLook::Read) => {
            FilesState::Listed(facts.files.iter().filter(|file| folder_of(&file.path) == folder).cloned().collect())
        }
    }
}

pub fn change_items(changes: Vec<GitChange>) -> ChangesState {
    let item = |change: GitChange| ChangedFileView {
        path: change.path,
        kind: match change.kind {
            GitChangeKind::Added => ChangeKind::Added,
            GitChangeKind::Modified => ChangeKind::Modified,
            GitChangeKind::Deleted => ChangeKind::Deleted,
        },
        additions: change.additions,
        deletions: change.deletions,
        seen: change.seen,
    };
    ChangesState::Listed(changes.into_iter().map(item).collect())
}

pub fn hunks_with_omitted(hunks: Vec<GitHunk>) -> (Vec<UnifiedDiffHunkView>, usize) {
    let line = |(kind, text): (GitLineKind, String)| DiffLineView {
        kind: match kind {
            GitLineKind::Context => DiffLineKind::Context,
            GitLineKind::Added => DiffLineKind::Added,
            GitLineKind::Removed => DiffLineKind::Removed,
        },
        text,
    };
    let mut shown = Vec::new();
    let mut omitted = 0_usize;
    for hunk in hunks {
        if let Some(missing) = hunk.omitted_lines() {
            omitted = omitted.saturating_add(missing);
        } else {
            shown.push(UnifiedDiffHunkView { header: hunk.header, lines: hunk.lines.into_iter().map(line).collect() });
        }
    }
    (shown, omitted)
}

/// What the workspace page reads besides the window's own choices.
#[derive(Clone, Debug)]
pub struct WorkspaceSources<'a> {
    /// What was read of the workspace's files and changes.
    pub facts: Option<&'a WorkspaceFacts>,
    /// The terminals the window may use.
    pub terminals: Vec<feature_workspace::TerminalTabView>,
    pub locale: Locale,
}

/// The one of `terminals` that `window` shows: the one it chose while that is there, and otherwise the
/// first.
pub fn selected_terminal(
    window: &WorkspaceWindow,
    terminals: impl Iterator<Item = LeaseId> + Clone,
) -> Option<LeaseId> {
    window.selected_terminal.filter(|chosen| terminals.clone().any(|lease| lease == *chosen)).or_else(|| {
        let mut terminals = terminals;
        terminals.next()
    })
}

/// The full workspace page of a window.
pub fn page_props(
    directory: Option<&CanonicalDirectory>,
    window: &WorkspaceWindow,
    sources: WorkspaceSources<'_>,
    pane: Option<&codepuppy_preview::PaneSnapshot>,
) -> feature_workspace::ViewProps {
    let WorkspaceSources { facts, terminals, locale } = sources;
    let mut props = feature_workspace::ViewProps::for_directory(directory.cloned());
    props.tab = window.tab;
    props.files_shown = window.files_shown;
    props.folder.clone_from(&window.folder);
    props.review_shown = window.review_shown;
    props.selected_change.clone_from(&window.selected_change);
    if let Some(facts) = facts {
        props.files = files_in(facts, &window.folder);
        props.changes.clone_from(&facts.changes);
        if let Some(change) = &window.selected_change {
            props.hunks = facts.hunks.get(change).cloned().unwrap_or_default();
            props.omitted_diff_lines = facts.hunks_omitted.get(change).copied().unwrap_or(0);
        }
    }
    props.selected_terminal = selected_terminal(window, terminals.iter().map(|terminal| terminal.lease.lease_id));
    props.terminals = terminals;
    props.preview = preview_pane(pane);
    let of_file = |facts: &WorkspaceFacts| facts.beside.get(props.preview.file.as_deref()?).cloned();
    let kept = facts.and_then(of_file).unwrap_or_default();
    for KeptVersion { place, as_what } in kept {
        match as_what {
            KeptAs::Conflict => props.beside.push(place),
            KeptAs::StillOpen => {
                props.still_open.push(I18nCatalog::new(locale).filled(Message::WorkspaceFileStillOpen, &place));
            }
        }
    }
    let shown = pane.and_then(|pane| pane.current()).map(|shown| &shown.resource);
    props.shows_source = shown.is_some() && window.source_of.as_ref() == shown;
    props
}

/// Whether what `pane` shows is the text of a file, which can be edited.
pub fn shows_text(pane: &codepuppy_preview::PaneSnapshot) -> bool {
    use codepuppy_preview::{ContentKind, PreviewBody, PreviewStatus};
    let PreviewStatus::Ready(ready) = &pane.status else { return false };
    match &ready.kind {
        ContentKind::PlainCodeOrDiff | ContentKind::MarkdownDoc | ContentKind::SandboxedHtml => true,
        // A drawing is a text too.
        ContentKind::ImageMedia => {
            matches!(&ready.body, PreviewBody::Image { summary, .. } if summary.media_type == Some("image/svg+xml"))
        }
        _ => false,
    }
}

fn changed_part(part: ChangedPart) -> UnifiedDiffHunkView {
    let line = |(change, text)| {
        let kind = match change {
            LineChange::Stays => DiffLineKind::Context,
            LineChange::Goes => DiffLineKind::Removed,
            LineChange::Comes => DiffLineKind::Added,
        };
        DiffLineView { kind, text }
    };
    let [old, new] = part.begins;
    UnifiedDiffHunkView { header: format!("@@ -{old} +{new} @@"), lines: part.lines.into_iter().map(line).collect() }
}

/// Adds to `props` what the window is in the middle of: the folder it chooses, the files it changed and
/// has not saved with those `left` so by a window that closed, and the edit of `shown`, the file its preview is on.
pub fn show_work(
    props: &mut feature_workspace::ViewProps,
    directory: &CanonicalDirectory,
    work: &WindowWork,
    left: BTreeSet<String>,
    shown: Option<&DraftKey>,
    read: Option<FileVersion>,
) {
    props.switching = work.line == TypedLine::Folder;
    props.auto_save = match work.save_for(shown, read) {
        SaveState::None => AutoSaveStatus::Off,
        SaveState::Saving => AutoSaveStatus::Saving,
        SaveState::Saved => AutoSaveStatus::Saved,
        SaveState::Failed => AutoSaveStatus::Failed,
        SaveState::Unconfirmed => AutoSaveStatus::Unconfirmed,
    };
    let of_folder = work.drafts.iter().filter(|(key, draft)| key.directory == *directory && draft.is_changed());
    let changed: BTreeSet<String> = of_folder.map(|(key, _)| key.path.clone()).chain(left).collect();
    if let FilesState::Listed(files) = &mut props.files {
        let listed_files: BTreeSet<&str> =
            files.iter().filter(|file| file.kind == FileNodeKind::File).map(|file| file.path.as_str()).collect();
        let listed_folders: BTreeSet<&str> =
            files.iter().filter(|file| file.kind == FileNodeKind::Folder).map(|file| file.path.as_str()).collect();
        let (dirty_folders, missing) = missing_unsaved_entries(&props.folder, &listed_files, &listed_folders, &changed);
        for file in files.iter_mut() {
            file.dirty = match file.kind {
                FileNodeKind::Folder => dirty_folders.contains(&file.path),
                FileNodeKind::File => changed.contains(&file.path),
                FileNodeKind::Omitted { .. } => false,
            };
        }
        for (path, name) in missing {
            files.push(FileTreeItemView { path, name, kind: FileNodeKind::File, dirty: true, protected: false });
        }
    }
    props.draft = shown.and_then(|key| Some((key, work.drafts.get(key)?))).map(|(key, draft)| {
        let parts = draft.changed_parts();
        let incomparable = parts.is_none();
        DraftView {
            path: key.path.clone(),
            lines: draft.listed().map(|(index, text)| (index, text.to_owned())).collect(),
            line_count: draft.line_count(),
            selected: (work.line == TypedLine::File(key.clone())).then(|| draft.selected()),
            changed: draft.is_changed(),
            saving: work.is_saving(),
            problem: draft.error().map(draft_problem),
            diff: parts.unwrap_or_default().into_iter().map(changed_part).collect(),
            incomparable,
            outside: draft.outside(),
        }
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn each_window_sees_the_files_of_the_folder_it_is_in() {
        let row = |path: &str, depth, kind| TreeRow {
            path: path.to_owned(),
            name: path.rsplit('/').next().unwrap().to_owned(),
            depth,
            kind,
        };
        let rows = vec![
            row("docs", 0, TreeRowKind::Folder),
            row("docs/", 1, TreeRowKind::Unreadable),
            row("src", 0, TreeRowKind::Folder),
            row("src/src", 1, TreeRowKind::Folder),
            row("src/src/main.rs", 2, TreeRowKind::File),
            row("src/", 1, TreeRowKind::Omitted { count: 3, more: true }),
            row("README.md", 0, TreeRowKind::File),
        ];
        let asked = ["", "docs", "src", "src/src", "gone"].map(str::to_owned).into();
        let (files, folders) = tree_items(rows, &BTreeSet::from([String::from("src/src/main.rs")]), asked);
        let closed: Vec<&str> = files.iter().filter(|file| file.protected).map(|file| file.path.as_str()).collect();
        assert_eq!(closed, ["src/src/main.rs"]);
        let facts = WorkspaceFacts { files, folders, ..WorkspaceFacts::default() };
        let seen = |folder: &str| match files_in(&facts, folder) {
            FilesState::Listed(files) => files.into_iter().map(|item| item.name).collect(),
            state => vec![format!("{state:?}")],
        };
        assert_eq!(seen(""), ["docs", "src", "README.md"]);
        assert_eq!(seen("src"), ["src", "… +3"]);
        assert_eq!(seen("src/src"), ["main.rs"]);
        // One that cannot be read says so, one that is gone too, and one nobody looked into is awaited.
        assert_eq!((seen("docs"), seen("gone")), (vec![String::from("Failed")], vec![String::from("Failed")]));
        assert_eq!(seen("src/tests"), ["Reading"]);
    }
}
