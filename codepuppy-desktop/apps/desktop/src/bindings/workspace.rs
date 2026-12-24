//! Workspace binding: the workspace page and its preview pane. The workspace and preview domains
//! own the files, leases and panes; this binding only projects them.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{CanonicalDirectory, PreviewResourceRef};
use codepuppy_contracts::primitives::ResourceLease;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_ui::Message;
use codepuppy_workspace::{
    DomainError, DraftKey, FileError, FileFailure, FileRecoveryAction, GitChange, GitChangeKind, GitError, GitHunk,
    GitLineKind, IdentityError, SaveState, TreeRow, TreeRowKind, TypedLine, WindowWork,
};
use feature_workspace::{
    AutoSaveStatus, ChangeKind, ChangedFileView, DiffLineKind, DiffLineView, DraftProblemView, DraftStep, DraftView,
    FileNodeKind, FileTreeItemView, UnifiedDiffHunkView,
};

use crate::application::WorkspaceFacts;
use crate::application::WorkspaceWindow;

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
        DomainError::Git(GitError::NoRepository | GitError::Outside | GitError::Refused | GitError::NotRun(_)) => {
            Message::WorkspaceGitRefused
        }
        DomainError::TerminalNotStarted => Message::WorkspaceTerminalNotStarted,
        DomainError::TerminalEnded | DomainError::UnknownLease | DomainError::StaleLease => {
            Message::WorkspaceTerminalEnded
        }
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

/// The preview pane of one window, from the preview domain's pane.
pub fn preview_pane(pane: Option<&codepuppy_preview::PaneSnapshot>) -> feature_workspace::PreviewPaneView {
    use codepuppy_preview::{IntegrityStatus, PreviewBody, PreviewFailure, PreviewStatus};
    use feature_workspace::{IntegrityBadge, PreviewBodyView, PreviewPaneState, PreviewPaneView};
    let Some(pane) = pane else { return PreviewPaneView::default() };
    let file = pane.current().and_then(|entry| match &entry.resource {
        PreviewResourceRef::WorkspaceFile { relative_path, .. } => Some(relative_path.clone()),
        _ => None,
    });
    let state = match &pane.status {
        PreviewStatus::Empty => PreviewPaneState::Empty,
        PreviewStatus::Loading { kind, progress, .. } => {
            PreviewPaneState::Loading { format: Some(preview_format(kind)), percent: progress.percent() }
        }
        PreviewStatus::Converting { format, .. } => PreviewPaneState::Loading {
            format: Some(preview_format(&codepuppy_preview::ContentKind::OfficeDocument { format: *format })),
            percent: None,
        },
        PreviewStatus::Ready(ready) => PreviewPaneState::Ready {
            format: preview_format(&ready.kind),
            integrity: ready.content.as_ref().map(|content| match content.status {
                IntegrityStatus::Verified => IntegrityBadge::Verified,
                IntegrityStatus::Unverified => IntegrityBadge::Unverified,
            }),
            body: match &ready.body {
                PreviewBody::Text { text, .. } => PreviewBodyView::Text { text: text.clone() },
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
    PreviewPaneView { can_back: pane.can_go_back(), can_forward: pane.can_go_forward(), file, state }
}

/// The rows a listing found, as the page holds them, with the paths of those that are `protected`.
/// Which folders are open is each window's own choice, made by [`visible_files`].
pub fn tree_items(rows: Vec<TreeRow>, protected: &BTreeSet<String>) -> Vec<FileTreeItemView> {
    let item = |row: TreeRow| {
        let (name, kind) = match row.kind {
            TreeRowKind::Folder => (row.name, FileNodeKind::Folder { expanded: false }),
            TreeRowKind::File => (row.name, FileNodeKind::File),
            TreeRowKind::Omitted { count, more } => (format!("… +{count}"), FileNodeKind::Omitted { more }),
        };
        let protected = protected.contains(&row.path);
        FileTreeItemView { path: row.path, name, depth: row.depth, kind, dirty: false, protected }
    };
    rows.into_iter().map(item).collect()
}

/// The rows a window that opened `expanded` sees: a listing also holds what other windows opened.
fn visible_files(files: &[FileTreeItemView], expanded: &BTreeSet<String>) -> Vec<FileTreeItemView> {
    let mut visible = Vec::new();
    // Depth of the closed folder whose content is being passed over.
    let mut closed: Option<u16> = None;
    for item in files {
        if closed.is_some_and(|depth| item.depth > depth) {
            continue;
        }
        closed = None;
        let mut item = item.clone();
        if let FileNodeKind::Folder { expanded: open } = &mut item.kind {
            *open = expanded.contains(&item.path);
            closed = (!*open).then_some(item.depth);
        }
        visible.push(item);
    }
    visible
}

pub fn change_items(changes: Vec<GitChange>) -> Vec<ChangedFileView> {
    let item = |change: GitChange| ChangedFileView {
        path: change.path,
        kind: match change.kind {
            GitChangeKind::Added => ChangeKind::Added,
            GitChangeKind::Modified => ChangeKind::Modified,
            GitChangeKind::Deleted => ChangeKind::Deleted,
        },
        additions: change.additions,
        deletions: change.deletions,
    };
    changes.into_iter().map(item).collect()
}

pub fn hunk_items(hunks: Vec<GitHunk>) -> Vec<UnifiedDiffHunkView> {
    let line = |(kind, text): (GitLineKind, String)| DiffLineView {
        kind: match kind {
            GitLineKind::Context => DiffLineKind::Context,
            GitLineKind::Added => DiffLineKind::Added,
            GitLineKind::Removed => DiffLineKind::Removed,
        },
        text,
    };
    let hunk =
        |hunk: GitHunk| UnifiedDiffHunkView { header: hunk.header, lines: hunk.lines.into_iter().map(line).collect() };
    hunks.into_iter().map(hunk).collect()
}

/// What the workspace page reads besides the window's own choices.
#[derive(Clone, Copy, Debug)]
pub struct WorkspaceSources<'a> {
    /// What was read of the workspace's files and changes.
    pub facts: Option<&'a WorkspaceFacts>,
    /// The terminal leases the window may use.
    pub terminals: &'a [ResourceLease],
    /// Leases whose terminal a PTY backend confirmed is running.
    pub running: &'a std::collections::BTreeSet<codepuppy_contracts::primitives::LeaseId>,
}

/// The full workspace page of a window. A terminal shows as running only when a PTY backend
/// confirmed it; a lease no backend took is shown as not running, never as a live shell.
pub fn page_props(
    directory: Option<&CanonicalDirectory>,
    window: &WorkspaceWindow,
    sources: WorkspaceSources<'_>,
    pane: Option<&codepuppy_preview::PaneSnapshot>,
) -> feature_workspace::ViewProps {
    let WorkspaceSources { facts, terminals, running } = sources;
    let mut props = feature_workspace::ViewProps::for_directory(directory.cloned());
    props.tab = window.tab;
    props.selected_file.clone_from(&window.selected_file);
    props.selected_change.clone_from(&window.selected_change);
    if let Some(facts) = facts {
        props.files = visible_files(&facts.files, &window.expanded_folders);
        props.changes.clone_from(&facts.changes);
        if let Some(change) = &window.selected_change {
            props.hunks = facts.hunks.get(change).cloned().unwrap_or_default();
        }
    }
    props.terminals = terminals
        .iter()
        .enumerate()
        .map(|(index, lease)| feature_workspace::TerminalTabView {
            lease: lease.clone(),
            title: format!("{}", index + 1),
            running: running.contains(&lease.lease_id),
        })
        .collect();
    let leases = || terminals.iter().map(|lease| lease.lease_id);
    let chosen = window.selected_terminal.filter(|chosen| leases().any(|lease| lease == *chosen));
    props.selected_terminal = chosen.or_else(|| leases().next());
    props.preview = preview_pane(pane);
    props
}

/// Lines of what a save changes that a page shows, of each kind.
const DRAFT_DIFF_LINES: usize = 200;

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

/// Adds to `props` what the window is in the middle of: the folder it chooses, the files it changed and
/// has not saved, and the edit of `shown`, the file its preview is on.
pub fn show_work(
    props: &mut feature_workspace::ViewProps,
    directory: &CanonicalDirectory,
    work: &WindowWork,
    shown: Option<&DraftKey>,
) {
    props.switching = work.line == TypedLine::Folder;
    props.auto_save = match work.save {
        SaveState::None => AutoSaveStatus::Off,
        SaveState::Saving => AutoSaveStatus::Saving,
        SaveState::Saved => AutoSaveStatus::Saved,
        SaveState::Failed => AutoSaveStatus::Failed,
        SaveState::Unconfirmed => AutoSaveStatus::Unconfirmed,
    };
    let of_folder = work.drafts.iter().filter(|(key, draft)| key.directory == *directory && draft.is_changed());
    let changed: BTreeSet<&str> = of_folder.map(|(key, _)| key.path.as_str()).collect();
    for file in &mut props.files {
        file.dirty = changed.contains(file.path.as_str());
    }
    props.draft = shown.and_then(|key| Some((key, work.drafts.get(key)?))).map(|(key, draft)| {
        let (gone, new) = draft.changed_lines(DRAFT_DIFF_LINES);
        let line = |kind| move |text| DiffLineView { kind, text };
        DraftView {
            path: key.path.clone(),
            lines: draft.listed().map(|(index, text)| (index, text.to_owned())).collect(),
            line_count: draft.line_count(),
            selected: (work.line == TypedLine::File(key.clone())).then(|| draft.selected()),
            changed: draft.is_changed(),
            saving: work.save == SaveState::Saving,
            problem: draft.error().map(draft_problem),
            diff: gone
                .into_iter()
                .map(line(DiffLineKind::Removed))
                .chain(new.into_iter().map(line(DiffLineKind::Added)))
                .collect(),
        }
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, LeaseOwner, ResourceLease};

    use super::*;

    #[test]
    fn a_terminal_shows_as_running_only_once_its_backend_confirmed_it() {
        let lease = |id: u64| ResourceLease {
            lease_id: LeaseId::new(id),
            owner: LeaseOwner::Application,
            generation: LeaseGeneration::new(1),
        };
        let terminals = [lease(1), lease(2)];
        let running: BTreeSet<LeaseId> = [LeaseId::new(2)].into();
        let sources = WorkspaceSources { facts: None, terminals: &terminals, running: &running };
        let props = page_props(None, &WorkspaceWindow::default(), sources, None);
        let shown: Vec<(u64, bool)> =
            props.terminals.iter().map(|tab| (tab.lease.lease_id.get(), tab.running)).collect();
        assert_eq!(shown, [(1, false), (2, true)], "a lease no backend took is not a live shell");
    }

    #[test]
    fn each_window_sees_the_folders_it_opened_itself() {
        let row = |path: &str, depth, kind| TreeRow {
            path: path.to_owned(),
            name: path.rsplit('/').next().unwrap().to_owned(),
            depth,
            kind,
        };
        let rows = vec![
            row("docs", 0, TreeRowKind::Folder),
            row("docs/a.md", 1, TreeRowKind::File),
            row("src", 0, TreeRowKind::Folder),
            row("src/src", 1, TreeRowKind::Folder),
            row("src/src/main.rs", 2, TreeRowKind::File),
            row("src/", 1, TreeRowKind::Omitted { count: 3, more: true }),
            row("README.md", 0, TreeRowKind::File),
        ];
        let files = tree_items(rows, &BTreeSet::from([String::from("src/src/main.rs")]));
        let closed: Vec<&str> = files.iter().filter(|file| file.protected).map(|file| file.path.as_str()).collect();
        assert_eq!(closed, ["src/src/main.rs"]);
        let seen = |expanded: &[&str]| -> Vec<String> {
            let expanded = expanded.iter().map(|path| (*path).to_owned()).collect();
            visible_files(&files, &expanded).into_iter().map(|item| item.path).collect()
        };
        assert_eq!(seen(&[]), ["docs", "src", "README.md"]);
        assert_eq!(seen(&["src", "src/src"]), ["docs", "src", "src/src", "src/src/main.rs", "src/", "README.md"]);
        assert_eq!(seen(&["src/src", "docs"]), ["docs", "docs/a.md", "src", "README.md"]);
        assert_eq!(files[5].name, "… +3");
    }
}
