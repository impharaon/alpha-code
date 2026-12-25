//! The files and the version control of an open folder: which of them may be written, when a save would
//! lose what somebody else wrote, what a failure means and what the user can do about it.
//!
//! Listing, reading, writing and running git belong to the adapters behind the ports here. They report
//! what happened and decide nothing, so the same requests over other adapters end the same way. Every
//! call waits for the disk: none belongs on the thread that draws.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
use codepuppy_contracts::storage::StorageFailure;

use crate::{DomainError, DraftKey, FileDraft, ReviewFile, TurnPatches, TurnReview};

/// Entries of one folder that are listed until more are asked for, and how many each further batch
/// holds; the rest is counted.
pub const FOLDER_ENTRIES: usize = 2_000;
/// Rows of one tree over all its expanded folders, first and with each further batch.
pub const TREE_ROWS: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TreeRowKind {
    Folder,
    File,
    /// Stands for `count` entries of the folder that are not listed. A larger limit lists more of
    /// them, unless all that is left are names the contracts cannot carry.
    Omitted {
        count: usize,
        more: bool,
    },
    /// The opened folder could not be read. Its path is the folder's with nothing after the separator.
    Unreadable,
}

/// One row of a workspace's file tree, in display order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    /// Workspace-relative, `/` between names on every system.
    pub path: String,
    pub name: String,
    pub depth: u16,
    pub kind: TreeRowKind,
}

/// How much of a tree is asked for: entries of long folders by their path, and rows of all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeLimits {
    pub folders: BTreeMap<String, usize>,
    pub rows: usize,
}

/// Why git gave no answer or made no change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GitError {
    #[error("git is not installed")]
    Missing,
    #[error("the workspace is not in a git repository")]
    NoRepository,
    #[error("the path is not inside the workspace")]
    Outside,
    #[error("git refused the request")]
    Refused,
    #[error("the file is not as it was seen")]
    Changed,
    #[error("git did not finish in time")]
    TimedOut,
    #[error("the answer of git is too large")]
    TooLarge,
    #[error("git could not be run: {0}")]
    NotRun(FileFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GitChangeKind {
    Added,
    Modified,
    Deleted,
}

/// A file whose content differs from what is staged, or that git does not know yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitChange {
    /// Workspace-relative.
    pub path: String,
    pub kind: GitChangeKind,
    pub additions: u32,
    pub deletions: u32,
    /// What the file held when it was compared, `None` when there was none: what is done about the change goes
    /// by this.
    pub seen: Option<RevisionToken>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GitLineKind {
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHunk {
    /// The `@@` line, or `… +N` for the lines a long diff leaves out.
    pub header: String,
    pub lines: Vec<(GitLineKind, String)>,
}

impl GitHunk {
    /// How many diff lines this truncation marker stands for (`… +N`); `None` for a normal hunk.
    pub fn omitted_lines(&self) -> Option<usize> {
        self.lines.is_empty().then(|| self.header.strip_prefix("… +")?.parse().ok()).flatten()
    }
}

/// Why an adapter did not read or write.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FileFailure {
    #[error("there is nothing at this path")]
    Missing,
    #[error("the path leads out of the folder")]
    Outside,
    #[error("the path names no regular file")]
    NotAFile,
    #[error("permission denied")]
    NoPermission,
    #[error("no space is left on the device")]
    Full,
    #[error("the disk did not do it")]
    Device,
    /// Only a write finds this.
    #[error("the file is not as it was expected")]
    Changed,
}

impl From<StorageFailure> for FileFailure {
    fn from(failure: StorageFailure) -> Self {
        match failure {
            StorageFailure::PermissionDenied => Self::NoPermission,
            StorageFailure::NotAFile => Self::NotAFile,
            StorageFailure::OutsideDataRoot => Self::Outside,
            StorageFailure::StorageFull => Self::Full,
            StorageFailure::Interrupted
            | StorageFailure::Unreadable
            | StorageFailure::KeyStoreUnavailable
            | StorageFailure::Other => Self::Device,
        }
    }
}

/// Reads an open folder. Links are followed, and nothing they lead to outside the folder is read.
pub trait FolderFilesPort: Send + Sync {
    /// The rows of the tree with the folders in `expanded` open.
    fn list(
        &self,
        root: &CanonicalDirectory,
        expanded: &BTreeSet<String>,
        limits: &TreeLimits,
    ) -> Result<Vec<TreeRow>, FileFailure>;
    /// Where the file at `path` really lies below `root`, also while there is none.
    fn place(&self, root: &CanonicalDirectory, path: &str) -> Result<String, FileFailure>;
    /// The real path of the file at `path`. It is a regular one that really lies below `root`.
    fn real(&self, root: &CanonicalDirectory, path: &str) -> Result<PathBuf, FileFailure>;
    /// The whole file at `path`, however large.
    fn read(&self, root: &CanonicalDirectory, path: &str) -> Result<Vec<u8>, FileFailure>;
}

/// Puts a file of an open folder in place as one step. One that is there already keeps its permissions,
/// and one nobody may write is refused, as is one that changed.
pub trait FileReplacePort: Send + Sync {
    /// `place` is what [`FolderFilesPort::place`] said. The file is compared with `expected`, `None` for
    /// one that is not there, right before it is replaced; another content is [`FileFailure::Changed`].
    fn replace(
        &self,
        root: &CanonicalDirectory,
        place: &str,
        expected: Option<&[u8]>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<FileFailure>>;
}

/// The version control of an open folder. What is done to a file is done to the one that was `seen`
/// ([`GitChange::seen`]): another one that lies there by then stays as it is, which is [`GitError::Changed`].
pub trait FolderGitPort: Send + Sync {
    fn changes(&self, root: &CanonicalDirectory) -> Result<Vec<GitChange>, GitError>;
    fn hunks(&self, root: &CanonicalDirectory, path: &str) -> Result<Vec<GitHunk>, GitError>;
    fn stage(&self, root: &CanonicalDirectory, path: &str, seen: Option<&RevisionToken>) -> Result<(), GitError>;
    /// Puts back what is staged at `path`.
    fn revert(&self, root: &CanonicalDirectory, path: &str, seen: Option<&RevisionToken>) -> Result<(), GitError>;
    /// Where `root` lies in its repository, with a `/` at the end; nothing at its top.
    fn prefix(&self, root: &CanonicalDirectory) -> Result<String, GitError>;
}

/// What the user can do about a file that was not opened or saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileRecoveryAction {
    /// This one is not edited here, or not any more.
    ChooseAnotherFile,
    /// Look at both versions, then take the one on the disk or write over it knowingly.
    CompareVersions,
    /// Write the file anew, or let it go.
    WriteAnew,
    /// Remove what is in the way and save again; what was typed is still there.
    RetryKeepEdit,
    /// Look what the file holds. It is never written again before that is known.
    LookUpSave,
}

impl FileRecoveryAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ChooseAnotherFile => "choose-another-file",
            Self::CompareVersions => "compare-versions",
            Self::WriteAnew => "write-anew",
            Self::RetryKeepEdit => "retry-keep-edit",
            Self::LookUpSave => "look-up-save",
        }
    }
}

/// Why a file was not opened for an edit, or an edit not saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum FileError {
    #[error("nobody writes this file here")]
    Protected,
    #[error("the file does not lie inside the open folder")]
    NotInFolder,
    #[error("there is no text to edit")]
    NoText,
    #[error("the file changed since it was opened; it was not written over")]
    ChangedOutside,
    #[error("the file is gone")]
    Gone,
    #[error("the open folder is gone")]
    FolderGone,
    #[error("the user may not read or write the file")]
    NoPermission,
    #[error("no space is left on the disk")]
    Full,
    #[error("the disk did not read or write the file")]
    Device,
    #[error("the file may have been written")]
    Unconfirmed,
}

impl FileError {
    pub const fn recovery(self) -> FileRecoveryAction {
        match self {
            Self::Protected | Self::NotInFolder | Self::NoText => FileRecoveryAction::ChooseAnotherFile,
            Self::ChangedOutside => FileRecoveryAction::CompareVersions,
            Self::Gone => FileRecoveryAction::WriteAnew,
            Self::FolderGone | Self::NoPermission | Self::Full | Self::Device => FileRecoveryAction::RetryKeepEdit,
            Self::Unconfirmed => FileRecoveryAction::LookUpSave,
        }
    }
}

impl From<FileFailure> for FileError {
    fn from(failure: FileFailure) -> Self {
        match failure {
            FileFailure::Missing => Self::Gone,
            FileFailure::Outside => Self::NotInFolder,
            FileFailure::NotAFile => Self::NoText,
            FileFailure::NoPermission => Self::NoPermission,
            FileFailure::Full => Self::Full,
            FileFailure::Device => Self::Device,
            FileFailure::Changed => Self::ChangedOutside,
        }
    }
}

/// One save of a file. It is known by what it was to write, so one whose outcome is not known is looked
/// up and never sent again.
#[derive(Clone, PartialEq, Eq)]
pub struct FileSave {
    pub(crate) file: DraftKey,
    /// What the file held when the user last saw it; `None` for one that was gone.
    pub(crate) expected: Option<Vec<u8>>,
    pub(crate) bytes: Vec<u8>,
    /// It was sent before: only what became of it is wanted.
    pub(crate) sent: bool,
}

impl FileSave {
    pub fn file(&self) -> &DraftKey {
        &self.file
    }
}

impl std::fmt::Debug for FileSave {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A file may hold secrets; only its size is shown.
        let mut shown = f.debug_struct("FileSave");
        shown.field("file", &self.file).field("bytes", &self.bytes.len()).field("sent", &self.sent).finish()
    }
}

/// How a save ended.
#[derive(Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    /// The file holds what was to be written.
    Saved,
    /// Nothing was written: the file holds `now` instead of what the user last saw; `None` when it is
    /// gone.
    Conflict { now: Option<Vec<u8>> },
    /// Nothing was written.
    Refused(FileError),
    /// It may have been written, and the file cannot be read now.
    Unconfirmed,
}

impl std::fmt::Debug for SaveOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Saved => f.write_str("Saved"),
            Self::Conflict { now } => write!(f, "Conflict({:?} bytes)", now.as_ref().map(Vec::len)),
            Self::Refused(error) => f.debug_tuple("Refused").field(error).finish(),
            Self::Unconfirmed => f.write_str("Unconfirmed"),
        }
    }
}

/// The rows a look at the tree found, and the paths of those nobody writes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeFound {
    pub rows: Vec<TreeRow>,
    pub protected: BTreeSet<String>,
}

/// The changed files, and the diffs of those asked for while they are among them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangesFound {
    pub changes: Vec<GitChange>,
    pub shown: BTreeMap<String, Vec<GitHunk>>,
}

/// Whether the fence of the terminals and engines keeps a place closed.
pub type Closes<'a> = &'a dyn Fn(&CanonicalDirectory) -> bool;

/// The files of the open folders, over the adapters of this composition. Copies share them.
#[derive(Clone)]
pub struct FolderDisk {
    pub files: Arc<dyn FolderFilesPort>,
    pub store: Arc<dyn FileReplacePort>,
    pub git: Arc<dyn FolderGitPort>,
}

impl std::fmt::Debug for FolderDisk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FolderDisk").finish_non_exhaustive()
    }
}

impl FolderDisk {
    /// The tree of `root` with the folders in `expanded` open.
    pub fn tree(
        &self,
        root: &CanonicalDirectory,
        expanded: &BTreeSet<String>,
        limits: &TreeLimits,
        closes: Closes<'_>,
    ) -> Result<TreeFound, DomainError> {
        let rows = self.files.list(root, expanded, limits).map_err(DomainError::NotListed)?;
        let closed = |row: &&TreeRow| is_protected(root, &row.path, closes);
        let protected = rows.iter().filter(closed).map(|row| row.path.clone()).collect();
        Ok(TreeFound { rows, protected })
    }

    /// The changed files of `root`, with the diffs of those in `selected`. A folder without version
    /// control has none.
    pub fn changes(&self, root: &CanonicalDirectory, selected: &BTreeSet<String>) -> Result<ChangesFound, DomainError> {
        let changes = match self.git.changes(root) {
            Err(GitError::Missing | GitError::NoRepository) => return Ok(ChangesFound::default()),
            changes => changes?,
        };
        let chosen = changes.iter().map(|change| &change.path).filter(|path| selected.contains(*path));
        let shown = chosen.map(|path| self.git.hunks(root, path).map(|hunks| (path.clone(), hunks)));
        let shown = shown.collect::<Result<_, _>>()?;
        Ok(ChangesFound { changes, shown })
    }

    /// `changed` as the user reviews it in `root`; `None` when that is under no version control, where
    /// nothing is ever compared.
    pub fn review(
        &self,
        root: &CanonicalDirectory,
        TurnPatches { opened, files }: TurnPatches,
    ) -> Result<Option<TurnReview>, DomainError> {
        match self.git.prefix(root) {
            Ok(prefix) => {
                let files = files.into_iter().map(|patch| ReviewFile::new(patch, &prefix)).collect();
                Ok(Some(TurnReview { opened, files }))
            }
            Err(GitError::Missing | GitError::NoRepository) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// What `file` holds now, for an edit.
    pub fn open(&self, file: &DraftKey, closes: Closes<'_>) -> Result<FileDraft, FileError> {
        if is_protected(&file.directory, &file.path, closes) {
            return Err(FileError::Protected);
        }
        FileDraft::open(self.files.read(&file.directory, &file.path)?).ok_or(FileError::NoText)
    }

    /// Writes `save` as one step while its file still holds what the user last saw: what somebody else
    /// wrote since is never lost. It has to lie really inside its folder, and links are followed first.
    pub fn save(&self, save: &FileSave, closes: Closes<'_>) -> SaveOutcome {
        if save.sent {
            return self.look_up(save);
        }
        let place = match self.writable(&save.file, closes) {
            Ok(place) => place,
            Err(refused) => return SaveOutcome::Refused(refused),
        };
        match self.holds(&save.file) {
            Err(failure) => return SaveOutcome::Refused(failure.into()),
            Ok(Some(now)) if now == save.bytes => return SaveOutcome::Saved,
            Ok(now) if now != save.expected => return SaveOutcome::Conflict { now },
            Ok(_) => {}
        }
        match self.store.replace(&save.file.directory, &place, save.expected.as_deref(), &save.bytes) {
            Ok(()) => SaveOutcome::Saved,
            // Somebody else came first. Nothing was written.
            Err(MutationFailure::Definite { error: FileFailure::Changed }) => match self.holds(&save.file) {
                Ok(Some(now)) if now == save.bytes => SaveOutcome::Saved,
                Ok(now) => SaveOutcome::Conflict { now },
                Err(failure) => SaveOutcome::Refused(failure.into()),
            },
            Err(MutationFailure::Definite { error }) => SaveOutcome::Refused(error.into()),
            Err(MutationFailure::Ambiguous { .. }) => self.look_up(save),
        }
    }

    /// What became of a `save` that was sent. Reads only.
    fn look_up(&self, save: &FileSave) -> SaveOutcome {
        match self.holds(&save.file) {
            Ok(Some(now)) if now == save.bytes => SaveOutcome::Saved,
            // It never arrived, so it may be sent again.
            Ok(now) if now == save.expected => SaveOutcome::Refused(FileError::Device),
            Ok(now) => SaveOutcome::Conflict { now },
            Err(_) => SaveOutcome::Unconfirmed,
        }
    }

    /// Where `file` really lies, if it may be written there.
    fn writable(&self, file: &DraftKey, closes: Closes<'_>) -> Result<String, FileError> {
        if is_protected(&file.directory, &file.path, closes) {
            return Err(FileError::Protected);
        }
        let place = self.files.place(&file.directory, &file.path).map_err(|failure| match failure {
            // The file itself may be missing here; its folder may not.
            FileFailure::Missing => FileError::FolderGone,
            other => other.into(),
        })?;
        if is_protected(&file.directory, &place, closes) { Err(FileError::Protected) } else { Ok(place) }
    }

    /// The bytes of `file` now; `None` when it is not there.
    fn holds(&self, file: &DraftKey) -> Result<Option<Vec<u8>>, FileFailure> {
        match self.files.read(&file.directory, &file.path) {
            Err(FileFailure::Missing) => Ok(None),
            read => read.map(Some),
        }
    }
}

/// Whether the file or folder at `path` below `root` is nobody's to write: it belongs to version
/// control, or `closes` says that every terminal and engine is kept out of it too.
fn is_protected(root: &CanonicalDirectory, path: &str, closes: Closes<'_>) -> bool {
    let below = CanonicalDirectory::new(format!("{}/{path}", root.as_str().trim_end_matches(['/', '\\'])));
    path.split(['/', '\\']).any(|name| name.eq_ignore_ascii_case(".git")) || below.is_ok_and(|below| closes(&below))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omitted_lines_parses_only_empty_truncation_markers() {
        let marker = GitHunk { header: String::from("… +101"), lines: Vec::new() };
        assert_eq!(marker.omitted_lines(), Some(101));
        let real =
            GitHunk { header: String::from("@@ -1,2 +1,3 @@"), lines: vec![(GitLineKind::Added, String::from("hi"))] };
        assert_eq!(real.omitted_lines(), None);
        let non_empty_marker =
            GitHunk { header: String::from("… +5"), lines: vec![(GitLineKind::Context, String::from("x"))] };
        assert_eq!(non_empty_marker.omitted_lines(), None);
    }
}
