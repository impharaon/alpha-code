//! The files and the version control of an open folder: which of them may be written, when a save would
//! lose what somebody else wrote, what a failure means and what the user can do about it.
//!
//! Listing, reading, writing and running git belong to the adapters behind the ports here. They report
//! what happened and decide nothing, so the same requests over other adapters end the same way. Every
//! call waits for the disk: none belongs on the thread that draws.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
use codepuppy_contracts::storage::StorageFailure;

use crate::commit::{
    CommitKind, CommitOutcome, ExpectedTarget, KeptAs, ObjectFacts, ObjectIdentity, RecoveryVerdict, TargetMatch,
    TargetState, UnknownCommit, UnprovenWindow, compare_target,
};
use crate::{DomainError, DraftKey, FileDraft, ReviewFile, SavedRun, TurnPatches, TurnReview};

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

/// How much of a tree is asked for: entries of long folders by their path, and rows of all. The first batch of each
/// unless a window asked for more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeLimits {
    pub folders: BTreeMap<String, usize>,
    pub rows: usize,
}

impl Default for TreeLimits {
    fn default() -> Self {
        Self { folders: BTreeMap::new(), rows: TREE_ROWS }
    }
}

impl TreeLimits {
    /// Asks for the next batch of `folder` as well. A tree that is full with the `rows` it has needs room for them too.
    pub fn ask_more(&mut self, folder: String, rows: usize) {
        let entries = self.folders.entry(folder).or_insert(FOLDER_ENTRIES);
        *entries = entries.saturating_add(FOLDER_ENTRIES);
        if rows >= self.rows {
            self.rows = self.rows.saturating_add(TREE_ROWS);
        }
    }
}

/// The opened folder, which has an empty path, and those on the way to `folder`, the last of them: a tree that is open
/// there lists each.
pub fn ways_to(folder: &str) -> Vec<String> {
    let ends = folder.match_indices('/').map(|(at, _)| at).chain((!folder.is_empty()).then_some(folder.len()));
    std::iter::once(String::new()).chain(ends.map(|end| folder[..end].to_owned())).collect()
}

/// Why git gave no answer or made no change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GitError {
    #[error("git is not installed")]
    Missing,
    /// There is none; one that cannot be read is any of the others.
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
    /// `None` when they were not counted: not every new file is read for that.
    pub additions: Option<u32>,
    pub deletions: u32,
    /// What the file held when it was compared, `None` when there was none: what is done about the change goes
    /// by this.
    pub seen: Option<RevisionToken>,
}

/// The revision token of a git submodule at commit `oid`.
pub fn git_submodule_revision(oid: &str) -> RevisionToken {
    RevisionToken::of_bytes(format!("codepuppy:git:submodule:{oid}").as_bytes())
}

/// Marks a listed git entry whose version could not be told when the list was drawn (a folder without a commit, an
/// unreadable file, or a file beyond the open budget on a system without an inode-change clock). Neither stage
/// nor revert changes it.
pub fn uncomparable_git_revision() -> RevisionToken {
    RevisionToken::of_bytes(b"codepuppy:git:uncomparable:v1\0")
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
    /// The runs with files in `root`. A folder nobody runs tasks for has none.
    fn runs(&self, _root: &CanonicalDirectory) -> Result<Vec<SavedRun>, FileFailure> {
        Ok(Vec::new())
    }
    /// Reads the file together with its platform object identity when available.
    fn read_observed(
        &self,
        root: &CanonicalDirectory,
        path: &str,
    ) -> Result<(Vec<u8>, Option<ObjectIdentity>), FileFailure> {
        self.read(root, path).map(|bytes| (bytes, None))
    }
    /// Inspects `path` without following a trailing symlink.
    fn object_facts(&self, _path: &Path) -> Option<ObjectFacts> {
        None
    }
    /// Whether `ObjectIdentity` moves with the file across atomic exchange (`true` on Unix `(dev, ino)`).
    fn identity_moves_with_object(&self) -> bool {
        false
    }
    /// Whether a program of this user has the file at `path` open and can write into it, whatever its name was when it
    /// was opened. `false` also where the system does not say.
    fn is_open_to_write(&self, _path: &Path) -> bool {
        false
    }
    /// Copies platform extended attributes and resource forks from `from` to `to` when supported.
    fn copy_attributes(&self, _from: &Path, _to: &Path) {}
    /// Creates an empty regular file exclusively at `path` (`O_CREAT | O_EXCL`) and returns its identity.
    /// `None` delegates to storage's standard exclusive creation.
    fn create_exclusive(&self, _path: &Path) -> Option<Result<Option<ObjectIdentity>, FileFailure>> {
        None
    }
    /// What the system says of the file in `slot` without a look at its content (`target_place` is what its identity
    /// goes by): another one after every write. Git's changes and what was saved are known again by it.
    fn git_stamp(&self, _slot: &Path, _target_place: &Path) -> Option<RevisionToken> {
        None
    }
}

/// Where the desired bytes of one [`FileCommitRequest`] come from.
pub enum CommitSource<'a> {
    /// Complete in-memory bytes of an edited user file, with optional expected bytes for legacy mocks.
    Bytes { bytes: &'a [u8], expected_bytes: Option<&'a [u8]> },
    /// Streams desired bytes (such as `git cat-file --filters`) directly into storage's exclusive stage path.
    WriteToPath(&'a mut dyn FnMut(&Path) -> Result<(), FileFailure>),
}

/// One file commit prepared by workspace or Git for storage to execute through [`crate::commit::commit_target`].
pub struct FileCommitRequest<'a> {
    pub root: &'a CanonicalDirectory,
    pub place: &'a str,
    pub kind: CommitKind,
    pub expected: ExpectedTarget,
    pub source: CommitSource<'a>,
}

/// What came out of the place of a file while it was saved and may hold what another program wrote, by the path of the
/// file. Each lies beside it under its own path until it is gone, which the next look sees to once nobody can write into
/// it any more and nothing is lost with it.
pub type KeptBeside = BTreeMap<String, Vec<KeptVersion>>;

/// One version that lies beside its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptVersion {
    /// Its path below the folder.
    pub place: String,
    pub as_what: KeptAs,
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

    /// Commits `request` through the unified domain commit state machine.
    fn commit_file(&self, request: &mut FileCommitRequest<'_>, files: &dyn FolderFilesPort) -> CommitOutcome {
        let _ = files;
        let CommitSource::Bytes { bytes, expected_bytes } = request.source else {
            return CommitOutcome::Failed(FileFailure::Device);
        };
        match self.replace(request.root, request.place, expected_bytes, bytes) {
            Ok(()) => CommitOutcome::Saved { new_identity: None, unproven: Vec::new() },
            Err(MutationFailure::Definite { error: FileFailure::Changed }) => {
                let match_kind = if matches!(request.expected, ExpectedTarget::Absent) {
                    TargetMatch::CreatedMeanwhile
                } else {
                    TargetMatch::OtherContent
                };
                CommitOutcome::Changed { match_kind, unproven: Vec::new() }
            }
            Err(MutationFailure::Definite { error }) => CommitOutcome::Failed(error),
            Err(MutationFailure::Ambiguous { .. }) => CommitOutcome::Unknown(UnknownCommit::DurabilityUnconfirmed),
        }
    }

    /// What stays beside the files of `root` since they were saved: what somebody else wrote, or can still write into.
    fn beside(&self, _root: &CanonicalDirectory) -> KeptBeside {
        KeptBeside::new()
    }

    /// Recovers pending commit records from the data root only (never scans user folders).
    fn recover_pending(&self, _files: &dyn FolderFilesPort, _closes: Closes<'_>) -> Vec<RecoveryVerdict> {
        Vec::new()
    }

    /// Recovers pending data-root commit records belonging to `root` only (never scans user folders,
    /// never blocks on unrelated folders, waits if recovery/commit on a record in `root` is in-flight).
    fn recover_pending_for(
        &self,
        _root: &CanonicalDirectory,
        _files: &dyn FolderFilesPort,
        _closes: Closes<'_>,
    ) -> Vec<RecoveryVerdict> {
        Vec::new()
    }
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
    /// Platform object identity of the version the user saw; `None` when absent or unavailable.
    pub(crate) expected_identity: Option<ObjectIdentity>,
    pub(crate) bytes: Vec<u8>,
    /// It was sent before: only what became of it is wanted.
    pub(crate) sent: bool,
}

impl FileSave {
    pub fn file(&self) -> &DraftKey {
        &self.file
    }

    pub const fn expected_identity(&self) -> Option<ObjectIdentity> {
        self.expected_identity
    }

    /// The file as the user last saw it.
    fn seen(&self) -> ExpectedTarget {
        match self.expected.as_deref() {
            Some(bytes) => ExpectedTarget::present_digest(RevisionToken::of_bytes(bytes), self.expected_identity),
            None => ExpectedTarget::Absent,
        }
    }

    /// The file as it is to be, whoever put it there.
    fn text(&self) -> ExpectedTarget {
        ExpectedTarget::present_digest(RevisionToken::of_bytes(&self.bytes), None)
    }
}

impl std::fmt::Debug for FileSave {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A file may hold secrets; only its size is shown.
        let mut shown = f.debug_struct("FileSave");
        shown
            .field("file", &self.file)
            .field("expected_identity", &self.expected_identity)
            .field("bytes", &self.bytes.len())
            .field("sent", &self.sent)
            .finish()
    }
}

/// How a save ended.
#[derive(Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    /// The file holds what was to be written. `stamp` is that of the file while it does: a part of a long one is known
    /// again by it.
    Saved { identity: Option<ObjectIdentity>, unproven: Vec<UnprovenWindow>, stamp: Option<RevisionToken> },
    /// Nothing was written: the file holds `now` instead of what the user last saw; `None` when it is
    /// gone.
    Conflict { now: Option<Vec<u8>>, identity: Option<ObjectIdentity>, reason: TargetMatch },
    /// Nothing was written.
    Refused(FileError),
    /// It may have been written, and the file cannot be read or confirmed now.
    Unconfirmed,
}

impl SaveOutcome {
    pub fn saved() -> Self {
        Self::Saved { identity: None, unproven: Vec::new(), stamp: None }
    }

    pub fn conflict(now: Option<Vec<u8>>, identity: Option<ObjectIdentity>, reason: TargetMatch) -> Self {
        Self::Conflict { now, identity, reason }
    }
}

impl std::fmt::Debug for SaveOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Saved { identity, unproven, .. } => {
                f.debug_struct("Saved").field("identity", identity).field("unproven", unproven).finish()
            }
            Self::Conflict { now, identity, reason } => {
                write!(f, "Conflict({:?} bytes, id={identity:?}, reason={reason:?})", now.as_ref().map(Vec::len))
            }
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

/// A file as one look at it found it.
struct Held {
    /// What it says; `None` when it is not there.
    bytes: Option<Vec<u8>>,
    identity: Option<ObjectIdentity>,
    /// The stamp it had before it was read and still had afterwards.
    stamp: Option<RevisionToken>,
}

impl Held {
    fn state(&self) -> TargetState {
        let Some(bytes) = &self.bytes else { return TargetState::Absent };
        TargetState::regular(self.identity, bytes.len() as u64, RevisionToken::of_bytes(bytes))
    }

    /// How a save ended that left this: its text is there.
    fn saved(self, unproven: Vec<UnprovenWindow>) -> SaveOutcome {
        SaveOutcome::Saved { identity: self.identity, unproven, stamp: self.stamp }
    }

    /// How a save ended that left this: somebody else's version is there, or none.
    fn conflict(self, reason: TargetMatch) -> SaveOutcome {
        SaveOutcome::Conflict { now: self.bytes, identity: self.identity, reason }
    }
}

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
    /// Recovers any pending commits recorded in the data root. Called once at application startup.
    pub fn recover_startup(&self, closes: Closes<'_>) -> Vec<RecoveryVerdict> {
        self.store.recover_pending(self.files.as_ref(), closes)
    }

    /// What lies beside the files of `root` since they were saved: what somebody else wrote, or can still write into.
    pub fn beside(&self, root: &CanonicalDirectory) -> KeptBeside {
        self.store.beside(root)
    }

    /// The tree of `root` with the folders in `expanded` open.
    pub fn tree(
        &self,
        root: &CanonicalDirectory,
        expanded: &BTreeSet<String>,
        limits: &TreeLimits,
        closes: Closes<'_>,
    ) -> Result<TreeFound, DomainError> {
        self.store.recover_pending_for(root, self.files.as_ref(), closes);
        let rows = self.files.list(root, expanded, limits).map_err(DomainError::NotListed)?;
        let closed = |row: &&TreeRow| is_protected_path(root, &row.path, closes);
        let protected = rows.iter().filter(closed).map(|row| row.path.clone()).collect();
        Ok(TreeFound { rows, protected })
    }

    /// The changed files of `root`, with the diffs of those in `selected`. A folder without version
    /// control has none; one whose repository cannot be read is not known to have none.
    pub fn changes(&self, root: &CanonicalDirectory, selected: &BTreeSet<String>) -> Result<ChangesFound, DomainError> {
        let changes = match self.git.changes(root) {
            Err(GitError::NoRepository) => return Ok(ChangesFound::default()),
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
                let size = |path: &str| {
                    let real = self.files.real(root, path).ok()?;
                    Some(self.files.object_facts(&real)?.bytes)
                };
                let reviewed = |patch| {
                    let file = ReviewFile::new(patch, &prefix);
                    ReviewFile { size: size(&file.path), ..file }
                };
                let files = files.into_iter().map(reviewed).collect();
                Ok(Some(TurnReview { opened, files }))
            }
            Err(GitError::NoRepository) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// What `file` holds now, for an edit.
    pub fn open(&self, file: &DraftKey, closes: Closes<'_>) -> Result<FileDraft, FileError> {
        if is_protected_path(&file.directory, &file.path, closes) {
            return Err(FileError::Protected);
        }
        self.store.recover_pending_for(&file.directory, self.files.as_ref(), closes);
        let (bytes, identity) = self.files.read_observed(&file.directory, &file.path)?;
        FileDraft::open_with_identity(bytes, identity).ok_or(FileError::NoText)
    }

    /// The real path of `file`, which another program is to get. Something else in its place is as good as gone.
    pub fn real(&self, file: &DraftKey) -> Result<PathBuf, FileError> {
        self.files.real(&file.directory, &file.path).map_err(|failure| match failure {
            FileFailure::NotAFile => FileError::Gone,
            other => other.into(),
        })
    }

    /// Writes `save` as one step while its file still holds what the user last saw: what somebody else
    /// wrote since is never lost. One that was sent before is only looked up. How it ended goes by what the file holds
    /// afterwards.
    pub fn save(&self, save: &FileSave, closes: Closes<'_>) -> SaveOutcome {
        if save.sent { self.look_up(save, closes) } else { self.write(save, closes) }
    }

    /// `save` has to lie really inside its folder, and links are followed first.
    fn write(&self, save: &FileSave, closes: Closes<'_>) -> SaveOutcome {
        let place = match self.writable(&save.file, closes) {
            Ok(place) => place,
            Err(refused) => return SaveOutcome::Refused(refused),
        };
        let recovered = self.store.recover_pending_for(&save.file.directory, self.files.as_ref(), closes);
        let any_uncertain = recovered.contains(&RecoveryVerdict::LeftUncertain);
        let (seen, text) = (save.seen(), save.text());
        let held = match self.look(&save.file) {
            Ok(held) => held,
            Err(failure) => return SaveOutcome::Refused(failure.into()),
        };
        let state = held.state();
        if compare_target(&text, &state).is_match() && !any_uncertain {
            return held.saved(Vec::new());
        }
        let reason = compare_target(&seen, &state);
        if reason.is_conflict() {
            return held.conflict(reason);
        }
        let mut request = FileCommitRequest {
            root: &save.file.directory,
            place: &place,
            kind: CommitKind::Save,
            expected: seen,
            source: CommitSource::Bytes { bytes: &save.bytes, expected_bytes: save.expected.as_deref() },
        };
        match self.store.commit_file(&mut request, self.files.as_ref()) {
            CommitOutcome::Saved { new_identity, unproven } => match self.look(&save.file) {
                // Another program may have written there since.
                Ok(held) => match compare_target(&text, &held.state()) {
                    there if there.is_match() => held.saved(unproven),
                    reason => held.conflict(reason),
                },
                // Something else has its place now.
                Err(failure @ (FileFailure::NotAFile | FileFailure::Outside)) => SaveOutcome::Refused(failure.into()),
                // It was written, and nothing says that it is not there any more.
                Err(_) => SaveOutcome::Saved { identity: new_identity, unproven, stamp: None },
            },
            // Somebody else came first. Nothing was written.
            CommitOutcome::Changed { match_kind, .. } => match self.look(&save.file) {
                Ok(held) if compare_target(&text, &held.state()).is_match() => held.saved(Vec::new()),
                Ok(held) => held.conflict(match_kind),
                Err(failure) => SaveOutcome::Refused(failure.into()),
            },
            CommitOutcome::Failed(error) => SaveOutcome::Refused(error.into()),
            CommitOutcome::Unknown(UnknownCommit::DurabilityUnconfirmed) => self.look_up(save, closes),
            CommitOutcome::Unknown(_) => SaveOutcome::Unconfirmed,
        }
    }

    /// What became of a `save` that was sent. Recovers pending data-root commit records for its folder first, then reads only.
    fn look_up(&self, save: &FileSave, closes: Closes<'_>) -> SaveOutcome {
        self.store.recover_pending_for(&save.file.directory, self.files.as_ref(), closes);
        let Ok(held) = self.look(&save.file) else { return SaveOutcome::Unconfirmed };
        let state = held.state();
        if compare_target(&save.text(), &state).is_match() {
            return held.saved(Vec::new());
        }
        match compare_target(&save.seen(), &state) {
            reason if reason.is_conflict() => held.conflict(reason),
            // It never arrived and the original content is untouched, so it may be sent again.
            _ => SaveOutcome::Refused(FileError::Device),
        }
    }

    /// Where `file` really lies, if it may be written there.
    fn writable(&self, file: &DraftKey, closes: Closes<'_>) -> Result<String, FileError> {
        if is_protected_path(&file.directory, &file.path, closes) {
            return Err(FileError::Protected);
        }
        let place = self.files.place(&file.directory, &file.path).map_err(|failure| match failure {
            // The file itself may be missing here; its folder may not.
            FileFailure::Missing => FileError::FolderGone,
            other => other.into(),
        })?;
        if is_protected_path(&file.directory, &place, closes) { Err(FileError::Protected) } else { Ok(place) }
    }

    /// Looks at `file` once, and only here: what is said of it goes by what was read then.
    fn look(&self, file: &DraftKey) -> Result<Held, FileFailure> {
        let stamp = || {
            let real = self.files.real(&file.directory, &file.path).ok()?;
            self.files.git_stamp(&real, &real)
        };
        let before = stamp();
        match self.files.read_observed(&file.directory, &file.path) {
            Ok((bytes, identity)) => {
                let stamp = before.filter(|before| stamp().as_ref() == Some(before));
                Ok(Held { bytes: Some(bytes), identity, stamp })
            }
            Err(FileFailure::Missing) => Ok(Held { bytes: None, identity: None, stamp: None }),
            Err(failure) => Err(failure),
        }
    }
}

/// Whether the file or folder at `path` below `root` is nobody's to write: it belongs to version
/// control, or `closes` says that every terminal and engine is kept out of it too.
pub fn is_protected_path(root: &CanonicalDirectory, path: &str, closes: Closes<'_>) -> bool {
    let below = CanonicalDirectory::new(format!("{}/{path}", root.as_str().trim_end_matches(['/', '\\'])));
    path.split(['/', '\\']).any(|name| name.eq_ignore_ascii_case(".git")) || below.is_ok_and(|below| closes(&below))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Mutex;

    use codepuppy_contracts::entities::WindowId;

    use super::*;
    use crate::commit::{FileVersion, ObjectIdentity, TargetMatch, UnprovenWindow};
    use crate::tests::Adapter;
    use crate::{Command, IdentityOptions, SaveState, UnsavedFiles, WindowWork, WorkspaceService};

    #[derive(Default)]
    struct FakeDisk {
        state: Mutex<Option<(Vec<u8>, ObjectIdentity)>>,
        commit_outcome: Mutex<Option<CommitOutcome>>,
        writes: Mutex<Vec<FileCommitRequestOwned>>,
        recovered: Mutex<usize>,
        /// What another program does right after the next commit.
        afterwards: Mutex<Option<fn(&Self)>>,
        /// Why the file cannot be read.
        unread: Mutex<Option<FileFailure>>,
        /// Why there is no real path of a file.
        unreal: Mutex<Option<FileFailure>>,
    }

    /// The stamp of a file that holds `bytes`.
    fn stamped(bytes: &[u8]) -> RevisionToken {
        RevisionToken::of_bytes(&[b"stamp of ", bytes].concat())
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct FileCommitRequestOwned {
        place: String,
        expected: ExpectedTarget,
        bytes: Vec<u8>,
    }

    impl FakeDisk {
        fn with_file(bytes: &[u8], object: u64) -> Arc<Self> {
            Arc::new(Self {
                state: Mutex::new(Some((bytes.to_vec(), ObjectIdentity { volume: 1, object }))),
                ..Self::default()
            })
        }

        fn set(&self, next: Option<(&[u8], u64)>) {
            *self.state.lock().unwrap() = next.map(|(b, obj)| (b.to_vec(), ObjectIdentity { volume: 1, object: obj }));
        }

        fn fails(&self, failure: FileFailure) {
            *self.unread.lock().unwrap() = Some(failure);
        }
    }

    impl FolderFilesPort for FakeDisk {
        fn list(
            &self,
            _: &CanonicalDirectory,
            _: &BTreeSet<String>,
            _: &TreeLimits,
        ) -> Result<Vec<TreeRow>, FileFailure> {
            Ok(Vec::new())
        }

        fn place(&self, _: &CanonicalDirectory, path: &str) -> Result<String, FileFailure> {
            Ok(path.to_owned())
        }

        fn real(&self, root: &CanonicalDirectory, path: &str) -> Result<PathBuf, FileFailure> {
            self.unreal.lock().unwrap().map_or_else(|| Ok(Path::new(root.as_str()).join(path)), Err)
        }

        fn read(&self, root: &CanonicalDirectory, path: &str) -> Result<Vec<u8>, FileFailure> {
            self.read_observed(root, path).map(|(bytes, _)| bytes)
        }

        fn read_observed(
            &self,
            _: &CanonicalDirectory,
            _: &str,
        ) -> Result<(Vec<u8>, Option<ObjectIdentity>), FileFailure> {
            self.unread.lock().unwrap().map_or(Ok(()), Err)?;
            self.state.lock().unwrap().as_ref().map(|(b, id)| (b.clone(), Some(*id))).ok_or(FileFailure::Missing)
        }

        fn git_stamp(&self, _: &Path, _: &Path) -> Option<RevisionToken> {
            self.state.lock().unwrap().as_ref().map(|(bytes, _)| stamped(bytes))
        }
    }

    impl FileReplacePort for FakeDisk {
        fn replace(
            &self,
            _: &CanonicalDirectory,
            _: &str,
            _: Option<&[u8]>,
            _: &[u8],
        ) -> Result<(), MutationFailure<FileFailure>> {
            Ok(())
        }

        fn commit_file(&self, request: &mut FileCommitRequest<'_>, _: &dyn FolderFilesPort) -> CommitOutcome {
            let CommitSource::Bytes { bytes, .. } = request.source else {
                return CommitOutcome::Failed(FileFailure::Device);
            };
            self.writes.lock().unwrap().push(FileCommitRequestOwned {
                place: request.place.to_owned(),
                expected: request.expected.clone(),
                bytes: bytes.to_vec(),
            });
            let next_id = Some(ObjectIdentity { volume: 1, object: 99 });
            let outcome = self.commit_outcome.lock().unwrap().take();
            let outcome = outcome.unwrap_or(CommitOutcome::Saved { new_identity: next_id, unproven: Vec::new() });
            if let CommitOutcome::Saved { new_identity, .. } = &outcome {
                *self.state.lock().unwrap() = new_identity.map(|identity| (bytes.to_vec(), identity));
                if let Some(act) = self.afterwards.lock().unwrap().take() {
                    act(self);
                }
            }
            outcome
        }

        fn recover_pending(&self, _: &dyn FolderFilesPort, _: Closes<'_>) -> Vec<RecoveryVerdict> {
            *self.recovered.lock().unwrap() += 1;
            Vec::new()
        }

        fn recover_pending_for(
            &self,
            _: &CanonicalDirectory,
            _: &dyn FolderFilesPort,
            _: Closes<'_>,
        ) -> Vec<RecoveryVerdict> {
            *self.recovered.lock().unwrap() += 1;
            Vec::new()
        }
    }

    struct NoGit;
    impl FolderGitPort for NoGit {
        fn changes(&self, _: &CanonicalDirectory) -> Result<Vec<GitChange>, GitError> {
            Err(GitError::NoRepository)
        }
        fn hunks(&self, _: &CanonicalDirectory, _: &str) -> Result<Vec<GitHunk>, GitError> {
            Err(GitError::NoRepository)
        }
        fn stage(&self, _: &CanonicalDirectory, _: &str, _: Option<&RevisionToken>) -> Result<(), GitError> {
            Err(GitError::NoRepository)
        }
        fn revert(&self, _: &CanonicalDirectory, _: &str, _: Option<&RevisionToken>) -> Result<(), GitError> {
            Err(GitError::NoRepository)
        }
        fn prefix(&self, _: &CanonicalDirectory) -> Result<String, GitError> {
            Err(GitError::NoRepository)
        }
    }

    #[test]
    fn another_program_gets_a_file_and_nothing_else_in_its_place() {
        let key = DraftKey { directory: CanonicalDirectory::new("/repo").unwrap(), path: String::from("a.txt") };
        let fake = FakeDisk::with_file(b"one\n", 10);
        let disk = FolderDisk { files: fake.clone(), store: fake.clone(), git: Arc::new(NoGit) };
        assert_eq!(disk.real(&key), Ok(PathBuf::from("/repo/a.txt")));
        for (failure, said) in [
            (FileFailure::NotAFile, FileError::Gone),
            (FileFailure::Missing, FileError::Gone),
            (FileFailure::Outside, FileError::NotInFolder),
        ] {
            *fake.unreal.lock().unwrap() = Some(failure);
            assert_eq!(disk.real(&key), Err(said), "{failure}");
        }
    }

    #[test]
    fn a_folder_is_listed_with_every_one_on_the_way_to_it() {
        assert_eq!(ways_to(""), [""]);
        assert_eq!(ways_to("src/bin/tools"), ["", "src", "src/bin", "src/bin/tools"]);
    }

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

    #[test]
    fn folder_disk_binds_overwrite_to_seen_version_and_never_conflicts_on_identical_content() {
        let root = CanonicalDirectory::new("/repo").unwrap();
        let key = DraftKey { directory: root.clone(), path: String::from("a.txt") };
        let fake = FakeDisk::with_file(b"one\n", 10);
        let disk = FolderDisk { files: fake.clone(), store: fake.clone(), git: Arc::new(NoGit) };
        let open_all = |_: &CanonicalDirectory| false;

        let mut draft = disk.open(&key, &open_all).unwrap();
        draft.type_line("mine");
        let mut work = WindowWork { drafts: [(key.clone(), draft)].into(), ..WindowWork::default() };

        // Same content on a recreated inode is never a conflict (Ruling 4).
        fake.set(Some((b"one\n", 20)));
        let save = work.start_save(&key, false).unwrap();
        let outcome = disk.save(&save, &open_all);
        assert!(matches!(outcome, SaveOutcome::Saved { .. }), "same content must save, got: {outcome:?}");
        assert_eq!(work.settle_save(save, outcome), None);

        // External write changes content on a new inode -> Conflict (DeletedAndRecreated { content_also_changed: true }).
        work.drafts.get_mut(&key).unwrap().type_line("mine-2");
        fake.set(Some((b"theirs\n", 30)));
        let save2 = work.start_save(&key, false).unwrap();
        let outcome = disk.save(&save2, &open_all);
        assert_eq!(
            outcome,
            SaveOutcome::Conflict {
                now: Some(b"theirs\n".to_vec()),
                identity: Some(ObjectIdentity { volume: 1, object: 30 }),
                reason: TargetMatch::DeletedAndRecreated { content_also_changed: true },
            }
        );
        assert_eq!(work.settle_save(save2, outcome), Some(FileError::ChangedOutside));

        // User gives explicit permission to overwrite "theirs\n" (inode 30), but "later\n" (inode 40) arrives first!
        fake.set(Some((b"later\n", 40)));
        let overwrite = work.start_save(&key, true).unwrap();
        assert_eq!(overwrite.expected_identity(), Some(ObjectIdentity { volume: 1, object: 30 }));
        let outcome = disk.save(&overwrite, &open_all);
        assert_eq!(
            outcome,
            SaveOutcome::Conflict {
                now: Some(b"later\n".to_vec()),
                identity: Some(ObjectIdentity { volume: 1, object: 40 }),
                reason: TargetMatch::DeletedAndRecreated { content_also_changed: true },
            }
        );
        assert_eq!(work.settle_save(overwrite, outcome), Some(FileError::ChangedOutside));

        // Explicit overwrite now covers "later\n" (inode 40) and surfaces any unproven windows.
        *fake.commit_outcome.lock().unwrap() = Some(CommitOutcome::Saved {
            new_identity: Some(ObjectIdentity { volume: 1, object: 50 }),
            unproven: vec![UnprovenWindow::NonExchangePlaceholderGap],
        });
        let overwrite2 = work.start_save(&key, true).unwrap();
        assert_eq!(overwrite2.expected_identity(), Some(ObjectIdentity { volume: 1, object: 40 }));
        let saved = disk.save(&overwrite2, &open_all);
        assert_eq!(
            saved,
            SaveOutcome::Saved {
                identity: Some(ObjectIdentity { volume: 1, object: 50 }),
                unproven: vec![UnprovenWindow::NonExchangePlaceholderGap],
                stamp: Some(stamped(b"mine-2\n")),
            }
        );
        assert_eq!(work.settle_save(overwrite2, saved), None);
    }

    /// Another program may write right after a save. The file does not hold then what was saved: that is a conflict like
    /// any other, and what the user typed is found again after their window closed. A long file is shown in part and
    /// known by its stamp, which stands for the text it was read with.
    #[test]
    fn a_save_is_one_while_the_file_holds_its_text() {
        type Act = fn(&FakeDisk);
        let key = DraftKey { directory: CanonicalDirectory::new("/repo").unwrap(), path: String::from("a.txt") };
        let (window, other) = (WindowId::new(1), WindowId::new(2));
        let afterwards: [(Act, Option<FileError>, SaveState); 5] = [
            (|_| (), None, SaveState::Saved),
            (|disk| disk.set(Some((b"theirs\n", 30))), Some(FileError::ChangedOutside), SaveState::Failed),
            (|disk| disk.set(None), Some(FileError::Gone), SaveState::Failed),
            (|disk| disk.fails(FileFailure::NotAFile), Some(FileError::NoText), SaveState::Failed),
            // It was written, and nothing says that it is not there any more. Nothing says that it is either.
            (|disk| disk.fails(FileFailure::Device), None, SaveState::None),
        ];
        for (at, (act, error, state)) in afterwards.into_iter().enumerate() {
            let fake = FakeDisk::with_file(b"one\n", 10);
            let disk = FolderDisk { files: fake.clone(), store: fake.clone(), git: Arc::new(NoGit) };
            let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
            let (draft, mut typed) = (disk.open(&key, &|_| false).unwrap(), String::new());
            let save = service.with_work(window, |work| {
                work.begin_edit(&key, draft, &mut typed);
                work.type_line("mine");
                work.start_save(&key, false).unwrap()
            });
            *fake.afterwards.lock().unwrap() = Some(act);
            let outcome = disk.save(&save, &|_| false);
            assert_eq!(service.save_ended(window, save, outcome, &mut typed), error, "{at}");
            let shown = Some(FileVersion::Stamp(stamped(b"mine\n")));
            assert_eq!(service.with_work(window, |work| work.save_for(Some(&key), shown)), state, "{at}");

            service.handle(Command::CloseWindow { window }).unwrap();
            assert_eq!(service.take_up(other, &key), error.is_some(), "{at}");
            let found = service.with_work(other, |work| work.unsaved(&key));
            assert_eq!(found.as_deref(), error.map(|_| &b"mine\n"[..]), "{at}");
        }
    }

    #[test]
    fn unsaved_files_preserves_in_flight_save_as_unconfirmed_for_next_run_lookup() {
        let root = CanonicalDirectory::new("/repo").unwrap();
        let key = DraftKey { directory: root.clone(), path: String::from("a.txt") };
        let fake = FakeDisk::with_file(b"one\n", 10);
        let disk = FolderDisk { files: fake.clone(), store: fake.clone(), git: Arc::new(NoGit) };
        let open_all = |_: &CanonicalDirectory| false;

        let mut draft = disk.open(&key, &open_all).unwrap();
        draft.type_line("mine");
        let mut work = WindowWork { drafts: [(key.clone(), draft)].into(), ..WindowWork::default() };
        let _in_flight = work.start_save(&key, false).unwrap();

        // App killed while save is in flight: UnsavedFiles persists it; next run restores Unconfirmed!
        let stored = UnsavedFiles::of(work.drafts.iter());
        let decoded = UnsavedFiles::decode(&stored.encode()).unwrap();
        assert!(decoded.are(work.drafts.iter()));
        let (restored_key, restored_draft) = decoded.into_drafts().next().unwrap();
        assert_eq!(restored_key, key);
        assert_eq!(restored_draft.error(), Some(FileError::Unconfirmed));

        // Next run checks the old operation (sent = true) and NEVER writes blindly!
        let mut next_work = WindowWork { drafts: [(key.clone(), restored_draft)].into(), ..WindowWork::default() };
        let lookup = next_work.start_save(&key, true).unwrap();
        assert!(lookup.sent, "next run must look up the old save, never send blindly");
        // Opening checks data-root records for this folder only (never scans folders); lookup checks again!
        assert_eq!(*fake.recovered.lock().unwrap(), 1, "open checks data-root records for its folder");
        fake.set(Some((b"mine\n", 11)));
        let outcome = disk.save(&lookup, &open_all);
        assert_eq!(
            outcome,
            SaveOutcome::Saved {
                identity: Some(ObjectIdentity { volume: 1, object: 11 }),
                unproven: Vec::new(),
                stamp: Some(stamped(b"mine\n")),
            }
        );
        assert!(fake.writes.lock().unwrap().is_empty(), "lookup must not write");
        assert_eq!(*fake.recovered.lock().unwrap(), 2, "lookup recovers pending data-root records for its folder");
    }

    #[test]
    fn repro_4_remount_between_runs_with_same_content_must_not_refuse_save() {
        let root = CanonicalDirectory::new("/repo").unwrap();
        let key = DraftKey { directory: root.clone(), path: String::from("a.txt") };
        let fake = FakeDisk::with_file(b"one\n", 10);
        let disk = FolderDisk { files: fake.clone(), store: fake.clone(), git: Arc::new(NoGit) };
        let open_all = |_: &CanonicalDirectory| false;

        // Run 1: open file on volume 1, edit, quit without saving.
        let mut draft = disk.open(&key, &open_all).unwrap();
        draft.type_line("mine");
        let work = WindowWork { drafts: [(key.clone(), draft)].into(), ..WindowWork::default() };
        let persisted = UnsavedFiles::of(work.drafts.iter()).encode();

        // Between runs: external drive remounts with a new device/inode identity, same bytes "one\n".
        *fake.state.lock().unwrap() = Some((b"one\n".to_vec(), ObjectIdentity { volume: 2, object: 10 }));

        // Run 2: reopen draft from UnsavedFiles and plain-save (knowingly = false).
        let (restored_key, restored_draft) = UnsavedFiles::decode(&persisted).unwrap().into_drafts().next().unwrap();
        let mut next_work = WindowWork { drafts: [(restored_key, restored_draft)].into(), ..WindowWork::default() };
        let save = next_work.start_save(&key, false).unwrap();
        let outcome = disk.save(&save, &open_all);
        assert!(
            matches!(outcome, SaveOutcome::Saved { .. }),
            "remount with identical bytes across runs must save without conflict, got: {outcome:?}"
        );
    }
}
