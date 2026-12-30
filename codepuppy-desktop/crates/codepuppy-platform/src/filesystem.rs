//! File-system adapters of the workspace and permission domains: the workspace's real-path
//! resolution ([`WorkspaceFsPorts`]), its bounded file tree and the files an edit reads
//! ([`FolderFilesPort`]) and git changes ([`WorkspaceGit`]), the read of a file pinned to a prompt
//! ([`read_pinned_file`]), of a file or folder the user names to import it ([`read_named_file`],
//! [`read_folder`]) and the permission domain's re-stat of a directory-write target. All of them
//! wait for the disk: none belongs on the thread that draws.
//!
//! Every read follows symlinks and changes nothing, and nothing outside the workspace's real
//! directory is listed, read, staged or reverted. Preview reads live in [`crate::preview_read`].

use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::ffi::OsStr;
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{ChildStdin, ExitStatus};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::{RevisionToken, Sha256Hasher};
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_permissions::directory_fence::{DirectoryStat, DirectoryStatFailure};
use codepuppy_preview::PreviewReadError;
use codepuppy_workspace::{
    CommitKind, CommitOutcome, CommitSource, ExpectedTarget, FOLDER_ENTRIES, FileCommitRequest, FileFailure,
    FileReplacePort, FileVersion, FolderFilesPort, FolderGitPort, GitChange, GitChangeKind, GitError, GitHunk,
    GitLineKind, ObjectFacts, ObjectIdentity, ObjectKind, SavedRun, TREE_ROWS, TreeLimits, TreeRow, TreeRowKind,
    WorkspaceFsPorts, git_submodule_revision, uncomparable_git_revision,
};

use crate::fs_identity::{
    ContainedFile, ContainmentError, canonical_path, contained_file, digest_if_stamp_matches, directory_identity,
    has_ctime_stamp, open_contained_file, resolve_contained_file, stat_revision,
};
use crate::hardening::{copy_extended_attributes, create_empty_exclusive, is_executable, make_executable};
use crate::network::cloud::output::{OutputRefusal, ProjectFolder};
use crate::network::cloud::runs::saved_runs;
use crate::process::{End, ManagedChild, ProcessSpec, Said};
use crate::{HostTarget, host_target};

/// Default bytes per preview chunk.
pub const DEFAULT_PREVIEW_CHUNK_BYTES: usize = 64 * 1024;

/// A real path as the contracts carry directories. `None` for one they cannot: a non-UTF-8 path, or
/// a Windows path outside a drive (`CanonicalDirectory` admits no network share).
fn canonical_directory(path: &Path) -> Option<CanonicalDirectory> {
    CanonicalDirectory::new(path.to_str()?).ok()
}

/// Resolves host directories with `realpath` (two symlinks to one folder converge).
#[derive(Clone, Copy, Debug, Default)]
pub struct PlatformWorkspaceFs;

impl WorkspaceFsPorts for PlatformWorkspaceFs {
    fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
        let path = Path::new(raw);
        // A relative path would resolve against the process's working directory, which no
        // request names.
        if !path.is_absolute() {
            return Err(StorageFailure::NotAFile);
        }
        let identity = directory_identity(path).map_err(|error| match error.kind() {
            ErrorKind::PermissionDenied => StorageFailure::PermissionDenied,
            ErrorKind::NotFound | ErrorKind::NotADirectory => StorageFailure::NotAFile,
            ErrorKind::Interrupted => StorageFailure::Interrupted,
            _ => StorageFailure::Other,
        })?;
        canonical_directory(&identity.canonical).ok_or(StorageFailure::Other)
    }
}

const fn failure_of(kind: ErrorKind) -> FileFailure {
    match kind {
        ErrorKind::NotFound => FileFailure::Missing,
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => FileFailure::NoPermission,
        ErrorKind::NotADirectory | ErrorKind::IsADirectory => FileFailure::NotAFile,
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => FileFailure::Full,
        _ => FileFailure::Device,
    }
}

const fn file_failure(refusal: ContainmentError) -> FileFailure {
    match refusal {
        ContainmentError::Missing => FileFailure::Missing,
        ContainmentError::Outside => FileFailure::Outside,
        ContainmentError::NotAFile => FileFailure::NotAFile,
        ContainmentError::Io(kind) => failure_of(kind),
    }
}

/// Object identity suitable for file commits: `(dev, ino)` on Unix (moves with the object across swap),
/// `(0, creation_time)` on Windows (invariant across `ReplaceFileW` moving a file to backup in the same folder).
fn commit_identity_of(metadata: &std::fs::Metadata) -> Option<ObjectIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(ObjectIdentity { volume: metadata.dev(), object: metadata.ino() })
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Some(ObjectIdentity { volume: 0, object: metadata.creation_time() })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = metadata;
        None
    }
}

impl FolderFilesPort for PlatformWorkspaceFs {
    fn list(
        &self,
        root: &CanonicalDirectory,
        expanded: &BTreeSet<String>,
        limits: &TreeLimits,
    ) -> Result<Vec<TreeRow>, FileFailure> {
        list_tree_with_limits(root, expanded, &limits.folders, limits.rows).map_err(file_failure)
    }

    fn place(&self, root: &CanonicalDirectory, path: &str) -> Result<String, FileFailure> {
        place_below(root, path).map_err(file_failure)?.to_str().map(str::to_owned).ok_or(FileFailure::Outside)
    }

    fn real(&self, root: &CanonicalDirectory, path: &str) -> Result<PathBuf, FileFailure> {
        Ok(pinned_file(root, path).map_err(file_failure)?.file)
    }

    fn read(&self, root: &CanonicalDirectory, path: &str) -> Result<Vec<u8>, FileFailure> {
        self.read_observed(root, path).map(|(bytes, _)| bytes)
    }

    fn runs(&self, root: &CanonicalDirectory) -> Result<Vec<SavedRun>, FileFailure> {
        ProjectFolder::open(Path::new(root.as_str())).and_then(|project| saved_runs(&project)).map_err(|refusal| {
            match refusal {
                OutputRefusal::Io(kind) => failure_of(kind),
                OutputRefusal::NotAFile => FileFailure::NotAFile,
                OutputRefusal::Changed => FileFailure::Changed,
                OutputRefusal::Outside => FileFailure::Outside,
            }
        })
    }

    fn read_observed(
        &self,
        root: &CanonicalDirectory,
        path: &str,
    ) -> Result<(Vec<u8>, Option<ObjectIdentity>), FileFailure> {
        let (mut file, meta) =
            open_contained_file(&pinned_file(root, path).map_err(file_failure)?).map_err(file_failure)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|error| failure_of(error.kind()))?;
        Ok((bytes, commit_identity_of(&meta)))
    }

    fn object_facts(&self, path: &Path) -> Option<ObjectFacts> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        let kind = if meta.file_type().is_symlink() {
            ObjectKind::Symlink
        } else if meta.is_dir() {
            ObjectKind::Directory
        } else if meta.is_file() {
            ObjectKind::RegularFile
        } else {
            ObjectKind::Other
        };
        Some(ObjectFacts { kind, identity: commit_identity_of(&meta), bytes: meta.len() })
    }

    fn identity_moves_with_object(&self) -> bool {
        cfg!(unix)
    }

    fn is_open_to_write(&self, path: &Path) -> bool {
        let file = std::fs::symlink_metadata(path).ok().and_then(|meta| commit_identity_of(&meta));
        file.is_some_and(crate::running_programs::is_open_to_write)
    }

    fn copy_attributes(&self, from: &Path, to: &Path) {
        copy_extended_attributes(from, to);
    }

    fn create_exclusive(&self, path: &Path) -> Option<Result<Option<ObjectIdentity>, FileFailure>> {
        Some(match create_empty_exclusive(path) {
            Ok(()) => Ok(self.object_facts(path).and_then(|facts| facts.identity)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Err(FileFailure::Changed),
            Err(error) => Err(failure_of(error.kind())),
        })
    }

    fn git_stamp(&self, slot: &Path, target_place: &Path) -> Option<RevisionToken> {
        if !has_ctime_stamp() {
            return None;
        }
        let stat = std::fs::symlink_metadata(slot).ok()?;
        stat_revision(target_place, &stat).ok().map(RevisionToken::from_digest)
    }
}

/// Maximum symlink hops followed while resolving a workspace target inside its root.
const MAX_SYMLINK_HOPS: usize = 40;

/// Normalizes `.` and `..` lexically, then canonicalizes the deepest existing prefix so comparisons
/// against `root` are consistent across platform symlinks (such as `/var` -> `/private/var`).
fn normalize_prefix(path: &Path) -> Result<PathBuf, ContainmentError> {
    let mut stack: Vec<Component<'_>> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match stack.last() {
                Some(Component::Normal(_)) => {
                    stack.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => return Err(ContainmentError::Outside),
            },
            other => stack.push(other),
        }
    }
    let normalized: PathBuf = stack.iter().collect();
    for ancestor in normalized.ancestors() {
        match canonical_path(ancestor) {
            Ok(real) => {
                let tail = normalized.strip_prefix(ancestor).map_err(|_| ContainmentError::Outside)?;
                return Ok(if tail.as_os_str().is_empty() { real } else { real.join(tail) });
            }
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(normalized)
}

/// Where `relative` really lies below the workspace `root`. Follows symlinks (including dangling
/// symlinks) inside `root` so a link stays a link and its target gets the write, while any link
/// escaping `root` is refused.
fn place_below(root: &CanonicalDirectory, relative: &str) -> Result<PathBuf, ContainmentError> {
    let names = contained_names(relative).filter(|names| names.file_name().is_some());
    let names = names.ok_or(ContainmentError::Outside)?;
    let root = contained_folder(root, "")?;
    let mut current = root.join(names);
    let mut hops = 0usize;
    'resolve: loop {
        let suffix = current.strip_prefix(&root).map_err(|_| ContainmentError::Outside)?.to_path_buf();
        if suffix.as_os_str().is_empty() {
            return Err(ContainmentError::Outside);
        }
        let parts: Vec<std::ffi::OsString> = suffix
            .components()
            .filter_map(|c| match c {
                Component::Normal(part) => Some(part.to_os_string()),
                _ => None,
            })
            .collect();
        let mut cursor = root.clone();
        for (idx, part) in parts.iter().enumerate() {
            cursor.push(part);
            match std::fs::symlink_metadata(&cursor) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    hops += 1;
                    if hops > MAX_SYMLINK_HOPS {
                        return Err(ContainmentError::Outside);
                    }
                    let target = std::fs::read_link(&cursor)?;
                    let base = cursor.parent().unwrap_or(&root);
                    let mut next = if target.is_absolute() { target } else { base.join(target) };
                    for tail in &parts[idx + 1..] {
                        next.push(tail);
                    }
                    let normalized = normalize_prefix(&next)?;
                    if !normalized.starts_with(&root) || normalized == root {
                        return Err(ContainmentError::Outside);
                    }
                    current = normalized;
                    continue 'resolve;
                }
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => break,
                Err(error) => return Err(error.into()),
            }
        }
        let below = current.strip_prefix(&root).map_err(|_| ContainmentError::Outside)?;
        return if below.as_os_str().is_empty() { Err(ContainmentError::Outside) } else { Ok(below.to_path_buf()) };
    }
}

/// The real directory and `(device, inode)` of a directory-write target now, as the permission
/// domain compares them before and after the user decides.
pub fn restat_directory(requested_path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
    let path = Path::new(requested_path);
    if !path.is_absolute() {
        return Err(DirectoryStatFailure::Unreadable);
    }
    match directory_identity(path) {
        Ok(identity) => {
            let canonical_dir = canonical_directory(&identity.canonical).ok_or(DirectoryStatFailure::Unreadable)?;
            Ok(DirectoryStat { canonical_dir, device_id: identity.device, inode_id: identity.inode, is_there: true })
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Err(DirectoryStatFailure::Missing),
        Err(_) => Err(DirectoryStatFailure::Unreadable),
    }
}

/// The same for a directory that may have to be made yet, told by the nearest one above it that is there.
pub fn plan_directory(requested_path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
    let path = Path::new(requested_path);
    for above in path.ancestors() {
        let named = above.to_str().ok_or(DirectoryStatFailure::Unreadable)?;
        match restat_directory(named) {
            Err(DirectoryStatFailure::Missing) => {}
            Ok(stat) if above == path => return Ok(stat),
            Ok(stat) => {
                let to_make = path.strip_prefix(above).map_err(|_| DirectoryStatFailure::Unreadable)?;
                let is_plain = to_make.components().all(|part| matches!(part, Component::Normal(_)));
                let made = Path::new(stat.canonical_dir.as_str()).join(to_make);
                let canonical_dir = is_plain.then(|| canonical_directory(&made)).flatten();
                let canonical_dir = canonical_dir.ok_or(DirectoryStatFailure::Unreadable)?;
                return Ok(DirectoryStat { canonical_dir, is_there: false, ..stat });
            }
            Err(failure) => return Err(failure),
        }
    }
    Err(DirectoryStatFailure::Unreadable)
}

/// The real path of `path` with every symlink of what exists resolved; non-existent plain trailing
/// components keep their names. Returns `None` when `path` is relative or cannot be resolved safely.
pub fn planned_path(path: &str) -> Option<String> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    let real = path.ancestors().find_map(|ancestor| {
        let directory = directory_identity(ancestor).ok()?.canonical;
        let rest = path.strip_prefix(ancestor).ok()?;
        if rest.as_os_str().is_empty() {
            return Some(Some(directory));
        }
        Some(match contained_file(&directory, rest) {
            Ok(file) => Some(file.file),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let plain = rest.components().all(|part| matches!(part, Component::Normal(_)));
                plain.then(|| directory.join(rest))
            }
            Err(_) => None,
        })
    })??;
    Some(real.to_str()?.to_owned())
}

/// Makes the directory `real`, a real path, where it is not there yet. Returns whether it is there now as itself: what
/// lies on the way may have become a link to somewhere else.
pub fn make_directory(real: &CanonicalDirectory) -> bool {
    let path = Path::new(real.as_str());
    let is_itself = || restat_directory(real.as_str()).is_ok_and(|stat| stat.canonical_dir == *real);
    let above = path.ancestors().find(|above| above.symlink_metadata().is_ok());
    let is_plain = above.is_some_and(|above| canonical_path(above).is_ok_and(|found| found == above));
    is_itself() || (is_plain && std::fs::create_dir_all(path).is_ok() && is_itself())
}

mod looks;
mod places;

pub use looks::restat_within;
pub use places::{PlacesSought, find_place, own_folder};

impl From<ContainmentError> for PreviewReadError {
    fn from(refusal: ContainmentError) -> Self {
        match refusal {
            ContainmentError::Missing => Self::NotFound,
            ContainmentError::Outside => Self::NotContained,
            ContainmentError::NotAFile => Self::NotAFile,
            ContainmentError::Io(ErrorKind::PermissionDenied) => Self::NoPermission,
            ContainmentError::Io(_) => Self::Io,
        }
    }
}

/// Why the operating system did not read what is there.
fn unread(error: std::io::Error) -> PreviewReadError {
    ContainmentError::from(error).into()
}

/// Names no tree shows: version control's own storage and what the Finder leaves behind.
const HIDDEN_NAMES: [&str; 2] = [".git", ".DS_Store"];

/// `relative` as names below a root; `None` when it could lead anywhere else.
fn contained_names(relative: &str) -> Option<PathBuf> {
    let path = Path::new(relative);
    path.components().all(|component| matches!(component, Component::Normal(_))).then(|| path.to_path_buf())
}

/// The real directory of `relative` below the workspace `root`; the root itself for an empty path.
fn contained_folder(root: &CanonicalDirectory, relative: &str) -> Result<PathBuf, ContainmentError> {
    let root = Path::new(root.as_str());
    // A root that now leads elsewhere is not the workspace that was opened.
    if canonical_path(root)? != root {
        return Err(ContainmentError::Outside);
    }
    let folder = canonical_path(&root.join(contained_names(relative).ok_or(ContainmentError::Outside)?))?;
    if !folder.starts_with(root) {
        return Err(ContainmentError::Outside);
    }
    Ok(folder)
}

/// The first entries of one folder, folders first.
#[derive(Default)]
struct FolderEntries {
    listed: Vec<(String, TreeRowKind)>,
    /// Entries past the limit.
    beyond: usize,
    /// Entries whose name the contracts cannot carry, so that they could not be opened either.
    unnamed: usize,
}

/// Every name is read, so the entries come in the same order whatever `limit` is, and no more than
/// `limit` of them are kept.
fn folder_entries(root: &CanonicalDirectory, relative: &str, limit: usize) -> Result<FolderEntries, ContainmentError> {
    let folder = contained_folder(root, relative)?;
    let mut found = FolderEntries::default();
    // Ordered as they are listed, the last one on top.
    let mut first = BinaryHeap::new();
    for entry in std::fs::read_dir(&folder)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            found.unnamed += 1;
            continue;
        };
        if HIDDEN_NAMES.contains(&name.as_str()) {
            continue;
        }
        let kind = entry.file_type()?;
        // A link to a folder opens like one only while it stays inside the workspace.
        let inside =
            || canonical_path(&entry.path()).is_ok_and(|real| real.starts_with(root.as_str()) && real.is_dir());
        let is_folder = kind.is_dir() || (kind.is_symlink() && inside());
        first.push((!is_folder, name.to_lowercase(), name));
        if first.len() > limit {
            first.pop();
            found.beyond += 1;
        }
    }
    let listed = |(is_file, _, name)| (name, if is_file { TreeRowKind::File } else { TreeRowKind::Folder });
    found.listed = first.into_sorted_vec().into_iter().map(listed).collect();
    Ok(found)
}

/// The file tree of the workspace `root` with the folders in `expanded` open. An expanded folder
/// that cannot be read or leads out of the workspace has one row that says so; only the root itself has to
/// be readable.
pub fn list_tree(root: &CanonicalDirectory, expanded: &BTreeSet<String>) -> Result<Vec<TreeRow>, ContainmentError> {
    list_tree_with_limits(root, expanded, &BTreeMap::new(), TREE_ROWS)
}

/// [`list_tree`] with room for more: `folder_limits` entries of the folders it names (by their path,
/// the root by an empty one) instead of [`FOLDER_ENTRIES`], and `tree_rows` rows over all of them.
pub fn list_tree_with_limits(
    root: &CanonicalDirectory,
    expanded: &BTreeSet<String>,
    folder_limits: &BTreeMap<String, usize>,
    tree_rows: usize,
) -> Result<Vec<TreeRow>, ContainmentError> {
    let mut listing = TreeListing { root, expanded, folder_limits, tree_rows, rows: Vec::new() };
    listing.push_folder("", 0)?;
    Ok(listing.rows)
}

struct TreeListing<'a> {
    root: &'a CanonicalDirectory,
    expanded: &'a BTreeSet<String>,
    folder_limits: &'a BTreeMap<String, usize>,
    tree_rows: usize,
    rows: Vec<TreeRow>,
}

impl TreeListing<'_> {
    fn push_folder(&mut self, folder: &str, depth: u16) -> Result<(), ContainmentError> {
        let limit = self.folder_limits.get(folder).copied().unwrap_or(FOLDER_ENTRIES);
        let FolderEntries { listed, mut beyond, unnamed } = folder_entries(self.root, folder, limit)?;
        // The one place a path is made: the folder's own path and the entry's name, joined once.
        let below = |name: &str| if folder.is_empty() { name.to_owned() } else { format!("{folder}/{name}") };
        for (name, kind) in listed {
            if self.rows.len() >= self.tree_rows {
                beyond += 1;
                continue;
            }
            let path = below(&name);
            let opens = kind == TreeRowKind::Folder && self.expanded.contains(&path);
            self.rows.push(TreeRow { path: path.clone(), name, depth, kind });
            if opens && self.push_folder(&path, depth.saturating_add(1)).is_err() {
                let (path, name, depth) = (format!("{path}/"), String::new(), depth.saturating_add(1));
                self.rows.push(TreeRow { path, name, depth, kind: TreeRowKind::Unreadable });
            }
        }
        let count = beyond + unnamed;
        if count > 0 {
            let kind = TreeRowKind::Omitted { count, more: beyond > 0 };
            self.rows.push(TreeRow { path: below(""), name: String::new(), depth, kind });
        }
        Ok(())
    }
}

/// The bytes of the regular file `relative` of the workspace `root`, as a prompt that names it with
/// `@` delivers them. More than `ceiling` bytes are refused, never cut.
pub fn read_pinned_file(root: &CanonicalDirectory, relative: &str, ceiling: u64) -> Result<Vec<u8>, PreviewReadError> {
    read_up_to(&pinned_file(root, relative)?, ceiling)
}

/// The regular file `relative` of the workspace `root`, resolved to where it really lies inside it.
fn pinned_file(root: &CanonicalDirectory, relative: &str) -> Result<ContainedFile, ContainmentError> {
    let names = contained_names(relative).ok_or(ContainmentError::Outside)?;
    let base = Path::new(root.as_str());
    let contained = resolve_contained_file(base, &names)?;
    // A root that now leads elsewhere is not the workspace that was opened.
    if contained.root == base { Ok(contained) } else { Err(ContainmentError::Outside) }
}

fn read_up_to(contained: &ContainedFile, ceiling: u64) -> Result<Vec<u8>, PreviewReadError> {
    read_with_mode(contained, ceiling).map(|(bytes, _)| bytes)
}

/// The bytes of a file and whether it can be run.
fn read_with_mode(contained: &ContainedFile, ceiling: u64) -> Result<(Vec<u8>, bool), PreviewReadError> {
    let (file, metadata) = open_contained_file(contained)?;
    let mut bytes = Vec::new();
    file.take(ceiling.saturating_add(1)).read_to_end(&mut bytes).map_err(unread)?;
    if bytes.len() as u64 > ceiling { Err(PreviewReadError::TooLarge) } else { Ok((bytes, is_executable(&metadata))) }
}

/// The real path of the regular file the user named with `path`, wherever its links lead, and its bytes.
/// More than `ceiling` bytes are refused, never cut.
pub fn read_named_file(path: &Path, ceiling: u64) -> Result<(PathBuf, Vec<u8>), PreviewReadError> {
    let real = canonical_path(path).map_err(unread)?;
    let (Some(folder), Some(name)) = (real.parent(), real.file_name()) else { return Err(PreviewReadError::NotAFile) };
    let contained = resolve_contained_file(folder, Path::new(name))?;
    let bytes = read_up_to(&contained, ceiling)?;
    Ok((contained.file, bytes))
}

/// What a folder holds, each file by its path in it with `/` between names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderFiles {
    pub files: BTreeMap<String, Vec<u8>>,
    /// Those of them that can be run.
    pub programs: BTreeSet<String>,
}

/// The files below `folder`. One with more than `entries` files and folders or `ceiling` bytes, or with one that
/// cannot be read, is refused as a whole.
pub fn read_folder(folder: &Path, entries: usize, ceiling: u64) -> Result<FolderFiles, PreviewReadError> {
    let root = directory_identity(folder).map_err(unread)?.canonical;
    let root = canonical_directory(&root).ok_or(PreviewReadError::NotContained)?;
    let (mut found_files, mut unread) = (FolderFiles::default(), vec![String::new()]);
    let (mut entries, mut ceiling) = (entries, ceiling);
    while let Some(folder) = unread.pop() {
        let found = folder_entries(&root, &folder, entries)?;
        if found.beyond + found.unnamed > 0 {
            return Err(PreviewReadError::TooLarge);
        }
        entries -= found.listed.len();
        for (name, kind) in found.listed {
            let path = if folder.is_empty() { name } else { format!("{folder}/{name}") };
            if kind == TreeRowKind::Folder {
                unread.push(path);
            } else {
                let (bytes, is_program) = read_with_mode(&pinned_file(&root, &path)?, ceiling)?;
                ceiling -= bytes.len() as u64;
                if is_program {
                    found_files.programs.insert(path.clone());
                }
                found_files.files.insert(path, bytes);
            }
        }
    }
    Ok(found_files)
}

const GIT_READ_TIMEOUT: Duration = Duration::from_secs(20);
/// Staging and reverting may run the filters the user configured (large files, for one).
const GIT_WRITE_TIMEOUT: Duration = Duration::from_secs(60);
const GIT_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
/// How long a git run past its deadline may take to end by itself.
const GIT_STOP_GRACE: Duration = Duration::from_millis(500);
/// Lines of one diff handed on; the rest is counted.
const DIFF_LINES: usize = 2_000;
const DIFF_LINE_CHARS: usize = 2_000;
/// Bytes of new files read to count their lines, over one listing.
const NEW_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Bytes of changed files read to know them again, over one listing. A file beyond it is known by its size and
/// by when it was written.
const SEEN_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum files opened during one `changes()` listing so large untracked trees never block the
/// serial Files lane; remaining entries keep their `stat_revision` stamp (one `lstat`, no open).
const SEEN_FILES: usize = 256;

#[cfg(test)]
thread_local! {
    static TEST_SEEN_OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Which changes [`WorkspaceGit::to_review`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewOf {
    Uncommitted,
    LastCommit,
}

/// The git changes of one workspace: what the working tree holds against what is staged.
///
/// The user's own git runs in the workspace's directory with a named environment, so a `GIT_DIR` of
/// the desktop's process never redirects it. Paths are literal, no external diff or text conversion
/// the repository configures is run, and reading takes no lock on the index.
#[derive(Clone, Debug)]
pub struct WorkspaceGit {
    git: PathBuf,
    root: CanonicalDirectory,
}

impl WorkspaceGit {
    pub fn new(root: CanonicalDirectory) -> Result<Self, GitError> {
        let git = installed_git().ok_or_else(|| repository_of(&root, GitError::Missing))?;
        Ok(Self { git, root })
    }

    /// Every changed file of the workspace, by path.
    pub fn changes(&self) -> Result<Vec<GitChange>, GitError> {
        self.inside_a_repository()?;
        let compared = |shown| self.read(&["diff", shown, "-z", "--no-renames", "--relative", "--no-ext-diff"]);
        let mut found = tracked_changes(&compared("--raw")?);
        // Before the lines are counted: what is written meanwhile is then another file than the one that is
        // shown, and stays.
        let mut unread = SEEN_BYTES;
        let mut unread_files = SEEN_FILES;
        for change in found.values_mut().filter(|change| change.kind != GitChangeKind::Deleted) {
            change.seen = if unread_files > 0 && unread > 0 {
                unread_files -= 1;
                self.seen(&change.path, &mut unread).0
            } else {
                self.seen(&change.path, &mut 0).0
            };
        }
        if !found.is_empty() {
            count_lines(&mut found, &compared("--numstat")?);
        }
        let listed = self.read(&["ls-files", "--others", "--exclude-standard", "-z"])?;
        let mut budget = NEW_FILE_BYTES;
        for path in records(&listed).flatten().map(str::to_owned) {
            // A folder with a repository of its own is listed with a trailing separator.
            if path.ends_with('/') {
                continue;
            }
            let (seen, content) = if unread_files > 0 && unread > 0 {
                unread_files -= 1;
                self.seen(&path, &mut unread)
            } else {
                self.seen(&path, &mut 0)
            };
            let content = content.filter(|content| content.len() as u64 <= budget);
            budget -= content.as_ref().map_or(0, |content| content.len() as u64);
            let additions = content.map(|content| {
                let ends = content.iter().filter(|byte| **byte == b'\n').count();
                let lines = ends + usize::from(content.last().is_some_and(|last| *last != b'\n'));
                if content.contains(&0) { 0 } else { u32::try_from(lines).unwrap_or(u32::MAX) }
            });
            let change = GitChange { path: path.clone(), kind: GitChangeKind::Added, additions, deletions: 0, seen };
            found.insert(path, change);
        }
        Ok(found.into_values().collect())
    }

    /// What somebody is to look through: everything that is not committed, or the last commit where nothing is open.
    /// `None` when there is neither. A file git was never told of is in neither, and is not handed on.
    pub fn to_review(&self) -> Result<Option<(ReviewOf, String)>, GitError> {
        self.inside_a_repository()?;
        let compared = |what: &str| {
            let args = ["diff", "--no-color", "--no-ext-diff", "--no-textconv", what, "--"];
            let (status, printed) = self.run(&args, GIT_READ_TIMEOUT)?;
            Ok(status.success().then(|| String::from_utf8_lossy(&printed).into_owned()))
        };
        let open = compared("HEAD")?.ok_or(GitError::Refused)?;
        if !open.trim().is_empty() {
            return Ok(Some((ReviewOf::Uncommitted, open)));
        }
        // The first commit follows on none.
        let last = compared("HEAD~1..HEAD")?.filter(|last| !last.trim().is_empty());
        Ok(last.map(|last| (ReviewOf::LastCommit, last)))
    }

    /// The unified diff of one changed file. A file of bytes that are not text has no hunks.
    pub fn hunks(&self, relative: &str) -> Result<Vec<GitHunk>, GitError> {
        let path = self.contained(relative)?;
        self.inside_a_repository()?;
        let known = self.read(&["ls-files", "-z", "--", &path])?;
        let shown = ["diff", "--no-color", "--no-renames", "--no-ext-diff", "--no-textconv"];
        let (status, printed) = if known.is_empty() {
            // Not in the index: everything in it is new. `--no-index` exits with 1 for a difference.
            self.run(&[&shown[..], &["--no-index", "--", "/dev/null", &path]].concat(), GIT_READ_TIMEOUT)?
        } else {
            self.run(&[&shown[..], &["--relative", "--", &path]].concat(), GIT_READ_TIMEOUT)?
        };
        match status.code() {
            Some(0 | 1) => Ok(parse_hunks(&String::from_utf8_lossy(&printed))),
            _ => Err(GitError::Refused),
        }
    }

    /// Stages ONLY the content that was `seen` at `relative` (a deletion included): builds the blob
    /// from the verified seen content first and updates `.git/index` for that single path only after
    /// confirming the working-tree entry still matches `seen`, so unseen edits never enter the index
    /// and index updates by other processes to other paths stay intact.
    pub fn stage(&self, relative: &str, seen: Option<&RevisionToken>) -> Result<(), GitError> {
        let path = self.contained(relative)?;
        self.inside_a_repository()?;
        if seen == Some(&uncomparable_git_revision()) {
            return Err(GitError::Refused);
        }
        let Some(expected) = seen else {
            if !self.is_as_seen(&path, None) {
                return Err(GitError::Changed);
            }
            let (status, _) = self.run(&["update-index", "--force-remove", "--", &path], GIT_WRITE_TIMEOUT)?;
            return if status.success() { Ok(()) } else { Err(GitError::Refused) };
        };

        let place = self.place(&path);
        let stat = match place.symlink_metadata() {
            Ok(stat) => stat,
            Err(err) if err.kind() == ErrorKind::NotFound => return Err(GitError::Changed),
            Err(err) => return Err(GitError::NotRun(failure_of(err.kind()))),
        };
        let prefix = self.prefix()?;
        let repo_path = format!("{prefix}{path}");

        if stat.is_dir() {
            // Only its commit goes into the index, whatever is not committed in it.
            let (_, oid) = self.submodule_commit(&place).ok_or(GitError::Changed)?;
            if git_submodule_revision(&oid) != *expected {
                return Err(GitError::Changed);
            }
            return self.update_index_entry("160000", &oid, &repo_path, &path);
        }

        if stat.file_type().is_symlink() {
            let target = place.read_link().map_err(|_| GitError::Changed)?;
            let says = target.into_os_string().into_encoded_bytes();
            if RevisionToken::of_bytes(&[b"a link to ", &*says].concat()) != *expected {
                return Err(GitError::Changed);
            }
            let (oid, _) = self.hash_blob_reader(std::io::Cursor::new(says), None)?;
            if !self.is_as_seen(&path, Some(expected)) {
                return Err(GitError::Changed);
            }
            return self.update_index_entry("120000", &oid, &repo_path, &path);
        }

        if !stat.is_file() {
            return Err(GitError::Changed);
        }

        let contained =
            resolve_contained_file(Path::new(self.root.as_str()), Path::new(&path)).map_err(|err| match err {
                ContainmentError::Missing | ContainmentError::NotAFile => GitError::Changed,
                ContainmentError::Outside => GitError::Outside,
                ContainmentError::Io(kind) => GitError::NotRun(failure_of(kind)),
            })?;
        let (file, fstat_before) = open_contained_file(&contained).map_err(|err| match err {
            ContainmentError::Missing | ContainmentError::NotAFile => GitError::Changed,
            ContainmentError::Outside => GitError::Outside,
            ContainmentError::Io(kind) => GitError::NotRun(failure_of(kind)),
        })?;
        if place.symlink_metadata().map_err(|_| GitError::Changed)?.file_type().is_symlink() {
            return Err(GitError::Changed);
        }
        let stamp_before = stat_revision(&place, &fstat_before).map_err(|_| GitError::Changed)?;
        let mode = if self.respects_file_mode() {
            if is_executable(&fstat_before) { "100755" } else { "100644" }
        } else if self.read(&["ls-files", "-s", "-z", "--", &path]).is_ok_and(|s| s.starts_with(b"100755 ")) {
            "100755"
        } else {
            "100644"
        };
        let file_check = file.try_clone().map_err(|err| GitError::NotRun(failure_of(err.kind())))?;
        let (oid, streamed_digest) = self.hash_blob_reader(file, Some(&repo_path))?;
        let is_as_seen = match streamed_digest {
            Some(digest) => digest == *expected,
            None => self.is_as_seen(&path, Some(expected)),
        };

        let fstat_after = file_check.metadata().map_err(|_| GitError::Changed)?;
        let link_after = place.symlink_metadata().map_err(|_| GitError::Changed)?;
        if link_after.file_type().is_symlink() || !link_after.is_file() {
            return Err(GitError::Changed);
        }
        let stamp_after = stat_revision(&place, &fstat_after).map_err(|_| GitError::Changed)?;
        let link_stamp_after = stat_revision(&place, &link_after).map_err(|_| GitError::Changed)?;
        let matches_seen = is_as_seen || (has_ctime_stamp() && RevisionToken::from_digest(stamp_before) == *expected);
        if !matches_seen || stamp_after != stamp_before || link_stamp_after != stamp_before {
            return Err(GitError::Changed);
        }

        self.update_index_entry(mode, &oid, &repo_path, &path)
    }

    fn respects_file_mode(&self) -> bool {
        cfg!(unix)
            && self
                .run(&["config", "--type=bool", "--get", "core.fileMode"], GIT_READ_TIMEOUT)
                .ok()
                .filter(|(status, _)| status.success())
                .is_none_or(|(_, out)| out.starts_with(b"true"))
    }

    fn update_index_entry(&self, mode: &str, oid: &str, repo_path: &str, relative_path: &str) -> Result<(), GitError> {
        let (status, _) =
            self.run(&["update-index", "--add", "--cacheinfo", mode, oid, repo_path], GIT_WRITE_TIMEOUT)?;
        if !status.success() {
            return Err(GitError::Refused);
        }
        let _ = self.run(&["update-index", "-q", "--refresh", "--", relative_path], GIT_WRITE_TIMEOUT);
        Ok(())
    }

    /// The blob git makes of what `reader` has, and the digest of all that. There is none when git ended well without it
    /// all, as it does for a file whose filter reads only a part.
    fn hash_blob_reader<R: Read + Send + 'static>(
        &self,
        mut reader: R,
        filter_repo_path: Option<&str>,
    ) -> Result<(String, Option<RevisionToken>), GitError> {
        let mut args = vec!["hash-object", "-w", "--stdin"];
        if let Some(repo_path) = filter_repo_path {
            args.extend(["--path", repo_path]);
        }
        let feed = move |stdin: &mut ChildStdin| -> Result<RevisionToken, ErrorKind> {
            let mut hasher = Sha256Hasher::new();
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => return Ok(RevisionToken::from_digest(hasher.finalize())),
                    Ok(n) => {
                        hasher.update(&buf[..n]);
                        stdin.write_all(&buf[..n]).map_err(|err| err.kind())?;
                    }
                    Err(err) if err.kind() == ErrorKind::Interrupted => {}
                    Err(err) => return Err(err.kind()),
                }
            }
        };
        let (status, fed, printed) =
            self.run_io(&args, GIT_WRITE_TIMEOUT, Some(feed), |pipe| read_at_most(pipe, GIT_OUTPUT_BYTES))?;
        let digest = match fed {
            Some(Ok(digest)) => Some(digest),
            None | Some(Err(ErrorKind::BrokenPipe)) => None,
            Some(Err(kind)) => return Err(GitError::NotRun(failure_of(kind))),
        };
        let (printed, whole) = printed.unwrap_or_default();
        if !whole {
            return Err(GitError::TooLarge);
        }
        if !status.success() {
            return Err(GitError::Refused);
        }
        Ok((parse_git_oid(&printed)?, digest))
    }

    /// Puts back what is staged at `relative` in place of the file that was `seen` there, handing
    /// regular-file commits to the single `FileReplacePort::commit_file` executor in `codepuppy-storage`.
    pub fn revert_with(
        &self,
        relative: &str,
        seen: Option<&RevisionToken>,
        store: &dyn FileReplacePort,
        files: &dyn FolderFilesPort,
    ) -> Result<(), GitError> {
        let path = self.contained(relative)?;
        self.inside_a_repository()?;
        if seen == Some(&uncomparable_git_revision()) {
            return Err(GitError::Refused);
        }
        let staged = self.read(&["ls-files", "-s", "-z", "--", &path])?;
        let place = self.place(&path);
        let is_folder = place.symlink_metadata().is_ok_and(|stat| stat.is_dir());
        let is_empty = || place.read_dir().is_ok_and(|mut entries| entries.next().is_none());
        // Git takes a folder that lies in the place of a deleted file away with all it holds.
        if seen.is_none() && is_folder && !is_empty() {
            return Err(GitError::Changed);
        }
        match staged.get(..7) {
            Some(mode @ (b"100644 " | b"100755 ")) if seen.is_none() || !is_folder => {
                self.put_back(&path, seen, mode == b"100755 ", store, files)
            }
            Some(b"160000 ") if is_folder && seen.is_some() => self.revert_submodule(&path, seen, &staged[7..]),
            // What git keeps of a link or of a repository that is not there is not the content of a file.
            _ => self.change(&path, seen, "checkout"),
        }
    }

    /// Puts a submodule back onto the staged commit `staged_rest` begins with, while it still is at the one that was
    /// `seen`. What was changed in its files since that commit is shown nowhere and stays, and the commit with it.
    fn revert_submodule(&self, path: &str, seen: Option<&RevisionToken>, staged_rest: &[u8]) -> Result<(), GitError> {
        let staged_oid = parse_git_oid(staged_rest.split(|b| *b == b' ').next().unwrap_or_default())?;
        let (sub_git, current_oid) = self.submodule_commit(&self.place(path)).ok_or(GitError::Changed)?;
        if Some(&git_submodule_revision(&current_oid)) != seen {
            return Err(GitError::Changed);
        }
        if !sub_git.read(&["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
            return Err(GitError::Refused);
        }
        // Nor is a file shown that git ignores now and keeps in that commit: it is somebody's own.
        let switch = ["checkout", "-q", "--no-overwrite-ignore", "--detach", &staged_oid];
        let (status, _) = sub_git.run(&switch, GIT_WRITE_TIMEOUT)?;
        if !status.success() {
            return Err(GitError::Refused);
        }
        let _ = self.run(&["update-index", "-q", "--refresh", "--", path], GIT_WRITE_TIMEOUT);
        Ok(())
    }

    /// Declares the expected target state and index-byte writer, then hands execution to the single
    /// `store.commit_file` executor (no duplicated commit loop or recovery in platform).
    fn put_back(
        &self,
        path: &str,
        seen: Option<&RevisionToken>,
        runs: bool,
        store: &dyn FileReplacePort,
        files: &dyn FolderFilesPort,
    ) -> Result<(), GitError> {
        if !self.is_as_seen(path, seen) {
            return Err(GitError::Changed);
        }
        let failed = |error: std::io::Error| match error.kind() {
            ErrorKind::NotFound | ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty => GitError::Changed,
            kind => GitError::NotRun(failure_of(kind)),
        };
        let place = self.place(path);
        let expected = match seen {
            None => {
                if place.symlink_metadata().is_ok_and(|stat| stat.is_dir()) {
                    // Git keeps no folders: an empty one in the place of a deleted file is removed before creating.
                    std::fs::remove_dir(&place).map_err(failed)?;
                }
                ExpectedTarget::Absent
            }
            Some(token) => self.expected_for(&place, token)?,
        };

        let staged_ref = format!(":./{path}");
        let mut git_error: Option<GitError> = None;
        let mut write_staged = |staged: &Path| -> Result<(), FileFailure> {
            let file = std::fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(staged)
                .map_err(|err| failure_of(err.kind()))?;
            if let Err(err) = self.write_out(&["cat-file", "--filters", &staged_ref], file) {
                git_error = Some(err);
                return Err(FileFailure::Device);
            }
            if runs {
                make_executable(staged).map_err(|err| failure_of(err.kind()))?;
            }
            Ok(())
        };

        let mut request = FileCommitRequest {
            root: &self.root,
            place: path,
            kind: CommitKind::GitRestore,
            expected,
            source: CommitSource::WriteToPath(&mut write_staged),
        };
        let outcome = store.commit_file(&mut request, files);
        if let Some(err) = git_error {
            return Err(err);
        }
        match outcome {
            CommitOutcome::Saved { .. } => Ok(()),
            CommitOutcome::Changed { .. } => Err(GitError::Changed),
            CommitOutcome::Failed(err) => Err(GitError::NotRun(err)),
            CommitOutcome::Unknown(_) => Err(GitError::NotRun(FileFailure::Device)),
        }
    }

    fn expected_for(&self, place: &Path, token: &RevisionToken) -> Result<ExpectedTarget, GitError> {
        let Ok(stat) = std::fs::symlink_metadata(place) else {
            return Ok(ExpectedTarget::present_digest(token.clone(), None));
        };
        if stat.is_dir() {
            return Ok(ExpectedTarget::SeenObject {
                kind: ObjectKind::Directory,
                version: FileVersion::Digest(token.clone()),
            });
        }
        if stat.file_type().is_symlink() {
            return Ok(ExpectedTarget::SeenObject {
                kind: ObjectKind::Symlink,
                version: FileVersion::Digest(token.clone()),
            });
        }
        if has_ctime_stamp()
            && let Ok(expected_stamp) = stat_revision(place, &stat)
            && RevisionToken::from_digest(expected_stamp) == *token
        {
            return match digest_if_stamp_matches(place, &expected_stamp) {
                Ok(Some(digest)) => Ok(ExpectedTarget::present_digest(RevisionToken::from_digest(digest), None)),
                Ok(None) => Err(GitError::Changed),
                Err(error) if error.kind() == ErrorKind::NotFound => Err(GitError::Changed),
                Err(error) => Err(GitError::NotRun(failure_of(error.kind()))),
            };
        }
        if stat.len() > SEEN_BYTES {
            return Err(GitError::Changed);
        }
        Ok(ExpectedTarget::present_digest(token.clone(), None))
    }

    /// Has git do `command` to the file that was `seen` at `path`.
    fn change(&self, path: &str, seen: Option<&RevisionToken>, command: &str) -> Result<(), GitError> {
        if !self.is_as_seen(path, seen) {
            return Err(GitError::Changed);
        }
        let (status, _) = self.run(&[command, "--", path], GIT_WRITE_TIMEOUT)?;
        if status.success() { Ok(()) } else { Err(GitError::Refused) }
    }

    fn place(&self, path: &str) -> PathBuf {
        Path::new(self.root.as_str()).join(path)
    }

    /// Whether the file at `path` still is the one that was `seen` there.
    fn is_as_seen(&self, path: &str, seen: Option<&RevisionToken>) -> bool {
        if seen == Some(&uncomparable_git_revision()) {
            return false;
        }
        if seen.is_none() {
            // The deletion of a file is staged also when a folder has taken its place.
            return match self.place(path).symlink_metadata() {
                Err(err) => err.kind() == ErrorKind::NotFound,
                Ok(stat) => stat.is_dir(),
            };
        }
        // It may have been listed beyond the file/byte open budget and stamped by stat_revision.
        [0, SEEN_BYTES].iter_mut().any(|unread| self.seen(path, unread).0.as_ref() == seen)
    }

    /// The repository at `place` and the commit it is at, when that is one of its own.
    fn submodule_commit(&self, place: &Path) -> Option<(WorkspaceGit, String)> {
        let real_sub = canonical_path(place).ok()?;
        if real_sub == Path::new(self.root.as_str()) {
            return None;
        }
        let sub_git = WorkspaceGit::new(canonical_directory(&real_sub)?).ok()?;
        if !sub_git.prefix().ok()?.is_empty() {
            return None;
        }
        let oid = parse_git_oid(&sub_git.read(&["rev-parse", "HEAD"]).ok()?).ok()?;
        Some((sub_git, oid))
    }

    /// What lies at `path` now, and its bytes when they were read, which they are while `unread` lasts. A link counts
    /// as what it says, as for git; anything whose version cannot be compared safely gets
    /// [`uncomparable_git_revision`].
    fn seen(&self, path: &str, unread: &mut u64) -> (Option<RevisionToken>, Option<Vec<u8>>) {
        let place = self.place(path);
        let stat = match place.symlink_metadata() {
            Ok(stat) => stat,
            Err(err) if err.kind() == ErrorKind::NotFound => return (None, None),
            Err(_) => return (Some(uncomparable_git_revision()), None),
        };
        // A repository of its own.
        if stat.is_dir() {
            let rev = self
                .submodule_commit(&place)
                .map_or_else(uncomparable_git_revision, |(_, oid)| git_submodule_revision(&oid));
            return (Some(rev), None);
        }
        if stat.file_type().is_symlink() {
            let Ok(target) = place.read_link() else {
                return (Some(uncomparable_git_revision()), None);
            };
            let says = target.into_os_string().into_encoded_bytes();
            return (Some(RevisionToken::of_bytes(&[b"a link to ", &*says].concat())), Some(says));
        }
        if !stat.is_file() {
            return (Some(uncomparable_git_revision()), None);
        }
        if *unread > 0 && stat.len() <= *unread {
            #[cfg(test)]
            TEST_SEEN_OPENS.with(|count| count.set(count.get() + 1));
            let Ok(bytes) = read_pinned_file(&self.root, path, *unread) else {
                return (Some(uncomparable_git_revision()), None);
            };
            *unread -= bytes.len() as u64;
            return (Some(RevisionToken::of_bytes(&bytes)), Some(bytes));
        }
        if !has_ctime_stamp() {
            return (Some(uncomparable_git_revision()), None);
        }
        let rev = stat_revision(&place, &stat).ok().map_or_else(uncomparable_git_revision, RevisionToken::from_digest);
        (Some(rev), None)
    }

    /// `relative` once it is sure to name something inside the workspace. The file may be missing or
    /// be a link itself, both of which git handles as such; the folder it is in may not lead away.
    fn contained(&self, relative: &str) -> Result<String, GitError> {
        let names = contained_names(relative).filter(|names| names.as_os_str() != OsStr::new(""));
        let names = names.ok_or(GitError::Outside)?;
        let own_storage = |name: &OsStr| name.eq_ignore_ascii_case(".git");
        if names.iter().any(own_storage) {
            return Err(GitError::Outside);
        }
        let mut folder = names.parent();
        while let Some(parent) = folder {
            match contained_folder(&self.root, &parent.to_string_lossy()) {
                Ok(_) => return Ok(relative.to_owned()),
                // The folder was deleted with the file.
                Err(ContainmentError::Missing) if parent != Path::new("") => folder = parent.parent(),
                Err(ContainmentError::Io(kind)) => return Err(GitError::NotRun(failure_of(kind))),
                Err(_) => return Err(GitError::Outside),
            }
        }
        Err(GitError::Outside)
    }

    /// Where the workspace lies in its repository, with a `/` at the end; nothing at its top.
    pub fn prefix(&self) -> Result<String, GitError> {
        self.inside_a_repository()?;
        let printed = self.read(&["rev-parse", "--show-prefix"])?;
        // A line break may be part of a name; only the one that ends the answer is not.
        let prefix = printed.strip_suffix(b"\n").unwrap_or(&printed);
        String::from_utf8(prefix.to_vec()).map_err(|_| GitError::Refused)
    }

    fn inside_a_repository(&self) -> Result<(), GitError> {
        let (status, printed) = self.run(&["rev-parse", "--is-inside-work-tree"], GIT_READ_TIMEOUT)?;
        match status.success() {
            true if printed.starts_with(b"true") => Ok(()),
            // Inside of the repository's own storage.
            true => Err(GitError::NoRepository),
            false => Err(repository_of(&self.root, GitError::Refused)),
        }
    }

    fn read(&self, args: &[&str]) -> Result<Vec<u8>, GitError> {
        let (status, printed) = self.run(args, GIT_READ_TIMEOUT)?;
        if status.success() { Ok(printed) } else { Err(GitError::Refused) }
    }

    fn run(&self, args: &[&str], timeout: Duration) -> Result<(ExitStatus, Vec<u8>), GitError> {
        let (status, printed) = self.run_with(args, timeout, |pipe| read_at_most(pipe, GIT_OUTPUT_BYTES))?;
        let (printed, whole) = printed.unwrap_or_default();
        if whole { Ok((status, printed)) } else { Err(GitError::TooLarge) }
    }

    /// Fills `file` with what git prints, however much that is.
    fn write_out(&self, args: &[&str], mut file: std::fs::File) -> Result<(), GitError> {
        let copy = move |mut pipe| std::io::copy(&mut pipe, &mut file);
        match self.run_with(args, GIT_WRITE_TIMEOUT, copy)? {
            (_, Some(Err(error))) => Err(GitError::NotRun(failure_of(error.kind()))),
            (status, Some(Ok(_))) if status.success() => Ok(()),
            _ => Err(GitError::Refused),
        }
    }

    /// `take` gets what git prints, on a thread of its own.
    fn run_with<T: Send + 'static>(
        &self,
        args: &[&str],
        timeout: Duration,
        take: impl FnOnce(Said) -> T + Send + 'static,
    ) -> Result<(ExitStatus, Option<T>), GitError> {
        let no_stdin: Option<fn(&mut ChildStdin)> = None;
        let (status, _, out) = self.run_io(args, timeout, no_stdin, take)?;
        Ok((status, out))
    }

    /// Runs git with optional `feed` writing to `stdin` and `take` reading `stdout` on dedicated threads. There is nothing
    /// of `feed` when git ended before that was through.
    fn run_io<I, T>(
        &self,
        args: &[&str],
        timeout: Duration,
        feed: Option<impl FnOnce(&mut ChildStdin) -> I + Send + 'static>,
        take: impl FnOnce(Said) -> T + Send + 'static,
    ) -> Result<(ExitStatus, Option<I>, Option<T>), GitError>
    where
        I: Send + 'static,
        T: Send + 'static,
    {
        const PASSED: &[&str] = &[
            "HOME",
            "PATH",
            "USER",
            "LOGNAME",
            "TMPDIR",
            "XDG_CONFIG_HOME",
            "SYSTEMROOT",
            "USERPROFILE",
            "HOMEDRIVE",
            "HOMEPATH",
            "APPDATA",
            "LOCALAPPDATA",
            "PROGRAMDATA",
            "PROGRAMFILES",
            "PATHEXT",
            "COMSPEC",
            "TEMP",
            "TMP",
        ];
        let base = ProcessSpec::new(&self.git, self.root.as_str())
            .inherit_env(PASSED)
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0");
        let options = ["--no-pager", "--literal-pathspecs", "-c", "core.fsmonitor=false", "-c", "core.quotePath=false"];
        let spec = options.iter().chain(args).fold(base, |spec, arg| spec.arg(*arg));
        let failed = |error: std::io::Error| GitError::NotRun(failure_of(error.kind()));
        let end = End::new().map_err(failed)?;
        let mut child = ManagedChild::spawn(&spec).map_err(failed)?;
        let fed = match (feed, child.take_stdin()) {
            (Some(feed), Some(mut stdin)) => {
                let (tells, fed) = mpsc::channel();
                thread::spawn(move || {
                    // Before the pipe closes, so that this is known once git has read all there was to it.
                    tells.send(feed(&mut stdin)).ok();
                    drop(stdin);
                });
                Some(fed)
            }
            (_, stdin) => {
                drop(stdin);
                None
            }
        };
        let answer = child.take_stdout().map(|pipe| end.of(pipe)).map(|said| thread::spawn(move || take(said)));
        // Read so that git never waits for it, and shown nowhere.
        let complaint = child.take_stderr().map(|pipe| end.of(pipe));
        let complaint = complaint.map(|said| thread::spawn(move || read_at_most(said, 0)));
        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_status().map_err(failed)? {
                Some(status) => break status,
                None if Instant::now() >= deadline => {
                    child.stop(GIT_STOP_GRACE);
                    return Err(GitError::TimedOut);
                }
                None => thread::sleep(Duration::from_millis(5)),
            }
        };
        end.has_come();
        if let Some(complaint) = complaint {
            complaint.join().ok();
        }
        // Not waited for: others may hold the pipe and read nothing, and then `feed` never comes back.
        let fed = fed.and_then(|fed| fed.try_recv().ok());
        Ok((status, fed, answer.and_then(|answer| answer.join().ok())))
    }
}

/// Why nothing is known of the repository `root` is in: `unread` when there is one. Git answers for one it cannot
/// read, be it broken or somebody else's, as it does for a folder without one.
fn repository_of(root: &CanonicalDirectory, unread: GitError) -> GitError {
    /// What every repository has. Git takes a folder without any of it for no repository.
    const KEPT: [&str; 3] = ["HEAD", "objects", "refs"];
    let is_there = |place: &Path| match place.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(false),
        Err(error) => Err(GitError::NotRun(failure_of(error.kind()))),
    };
    let holds_one = |folder: &Path| {
        let storage = folder.join(".git");
        // A worktree and a submodule have a file there that says where it is.
        let is_folder = storage.metadata().is_ok_and(|found| found.is_dir());
        if !is_folder {
            return is_there(&storage);
        }
        KEPT.iter().try_fold(false, |found, name| Ok(found || is_there(&storage.join(name))?))
    };
    let disk = |folder: &Path| folder.metadata().ok().and_then(|found| commit_identity_of(&found)).map(|it| it.volume);
    let root = Path::new(root.as_str());
    // Git looks no further than the disk the folder is on.
    for folder in root.ancestors().take_while(|folder| disk(folder) == disk(root)) {
        match holds_one(folder) {
            Ok(false) => {}
            Ok(true) => return unread,
            Err(error) => return error,
        }
    }
    GitError::NoRepository
}

fn parse_git_oid(printed: &[u8]) -> Result<String, GitError> {
    let trimmed = printed.strip_suffix(b"\n").unwrap_or(printed);
    let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
    if !matches!(trimmed.len(), 40 | 64) || !trimmed.iter().all(u8::is_ascii_hexdigit) {
        return Err(GitError::Refused);
    }
    String::from_utf8(trimmed.to_vec()).map_err(|_| GitError::Refused)
}

/// The git the user installed, run in the folder it is asked about; hands file restores to the
/// single `FileReplacePort` executor in `codepuppy-storage`.
#[derive(Clone)]
pub struct PlatformFolderGit {
    store: Arc<dyn FileReplacePort>,
    files: Arc<dyn FolderFilesPort>,
}

impl std::fmt::Debug for PlatformFolderGit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlatformFolderGit").finish_non_exhaustive()
    }
}

impl PlatformFolderGit {
    pub fn new(store: Arc<dyn FileReplacePort>, files: Arc<dyn FolderFilesPort>) -> Self {
        Self { store, files }
    }
}

impl FolderGitPort for PlatformFolderGit {
    fn changes(&self, root: &CanonicalDirectory) -> Result<Vec<GitChange>, GitError> {
        WorkspaceGit::new(root.clone())?.changes()
    }

    fn hunks(&self, root: &CanonicalDirectory, path: &str) -> Result<Vec<GitHunk>, GitError> {
        WorkspaceGit::new(root.clone())?.hunks(path)
    }

    fn stage(&self, root: &CanonicalDirectory, path: &str, seen: Option<&RevisionToken>) -> Result<(), GitError> {
        WorkspaceGit::new(root.clone())?.stage(path, seen)
    }

    fn revert(&self, root: &CanonicalDirectory, path: &str, seen: Option<&RevisionToken>) -> Result<(), GitError> {
        WorkspaceGit::new(root.clone())?.revert_with(path, seen, self.store.as_ref(), self.files.as_ref())
    }

    fn prefix(&self, root: &CanonicalDirectory) -> Result<String, GitError> {
        WorkspaceGit::new(root.clone())?.prefix()
    }
}

/// Reads `pipe` to its end and keeps the first `cap` bytes; `true` when those are all.
fn read_at_most(mut pipe: impl Read, cap: usize) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut whole = true;
    let mut chunk = [0u8; 16 * 1024];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => return (kept, whole),
            Ok(read) => {
                let room = read.min(cap - kept.len());
                kept.extend_from_slice(&chunk[..room]);
                whole &= room == read;
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return (kept, false),
        }
    }
}

/// The git the user installed. On macOS `/usr/bin/git` only offers to install the developer tools
/// when there are none, so the tools themselves are looked for.
pub(crate) fn installed_git() -> Option<PathBuf> {
    let name = if host_target() == HostTarget::Windows { "git.exe" } else { "git" };
    let known: &[&str] = match host_target() {
        HostTarget::MacOs => &[
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/var/db/xcode_select_link/usr/bin",
            "/Library/Developer/CommandLineTools/usr/bin",
            "/Applications/Xcode.app/Contents/Developer/usr/bin",
        ],
        HostTarget::Windows => &["C:\\Program Files\\Git\\cmd"],
        HostTarget::Linux | HostTarget::Other => &["/usr/bin", "/usr/local/bin"],
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let offers_an_install = |folder: &PathBuf| host_target() == HostTarget::MacOs && folder == Path::new("/usr/bin");
    std::env::split_paths(&path)
        .filter(|folder| folder.is_absolute() && !offers_an_install(folder))
        .chain(known.iter().map(PathBuf::from))
        .map(|folder| folder.join(name))
        .find(|git| git.is_file())
}

/// The records of a `-z` listing. `None` for one that is not UTF-8: it names no path the contracts can carry.
fn records(printed: &[u8]) -> impl Iterator<Item = Option<&str>> {
    printed.split(|byte| *byte == 0).filter(|record| !record.is_empty()).map(|record| std::str::from_utf8(record).ok())
}

/// The files of `git diff --raw -z --no-renames`: `:mode mode id id STATUS`, then the path, for each.
fn tracked_changes(printed: &[u8]) -> BTreeMap<String, GitChange> {
    let mut found: BTreeMap<String, GitChange> = BTreeMap::new();
    let mut records = records(printed);
    while let Some(raw) = records.next() {
        let Some(path) = records.next() else { break };
        let (Some(raw), Some(path)) = (raw, path) else { continue };
        let kind = match raw.rsplit(' ').next().and_then(|status| status.chars().next()) {
            Some('A') => GitChangeKind::Added,
            Some('D') => GitChangeKind::Deleted,
            _ => GitChangeKind::Modified,
        };
        let change = GitChange { path: path.to_owned(), kind, additions: Some(0), deletions: 0, seen: None };
        // A conflicted file is reported a second time.
        found.entry(path.to_owned()).or_insert(change);
    }
    found
}

/// Enters what `git diff --numstat -z --no-renames` says about the files in `found`: `added TAB deleted TAB path`
/// for each, with `-` for bytes that are no text.
fn count_lines(found: &mut BTreeMap<String, GitChange>, printed: &[u8]) {
    for record in records(printed).flatten() {
        let mut fields = record.splitn(3, '\t');
        let mut count = || fields.next().and_then(|count| count.parse().ok()).unwrap_or(0);
        let (additions, deletions) = (count(), count());
        if let Some(change) = fields.next().and_then(|path| found.get_mut(path)) {
            (change.additions, change.deletions) = (Some(additions), deletions);
        }
    }
}

/// The hunks of the unified diff of one file.
fn parse_hunks(printed: &str) -> Vec<GitHunk> {
    let mut hunks: Vec<GitHunk> = Vec::new();
    let (mut kept, mut omitted) = (0, 0usize);
    for line in printed.split_terminator('\n') {
        if line.starts_with("@@") {
            if kept < DIFF_LINES {
                hunks.push(GitHunk { header: line.to_owned(), lines: Vec::new() });
            }
            continue;
        }
        let Some(hunk) = hunks.last_mut() else { continue };
        let (kind, text) = match line.chars().next() {
            Some('+') => (GitLineKind::Added, &line[1..]),
            Some('-') => (GitLineKind::Removed, &line[1..]),
            Some(' ') => (GitLineKind::Context, &line[1..]),
            None => (GitLineKind::Context, ""),
            // "\ No newline at end of file"
            Some(_) => continue,
        };
        if kept >= DIFF_LINES {
            omitted += 1;
            continue;
        }
        kept += 1;
        let text = text.strip_suffix('\r').unwrap_or(text);
        let shown = match text.char_indices().nth(DIFF_LINE_CHARS) {
            Some((end, _)) => format!("{}…", &text[..end]),
            None => text.to_owned(),
        };
        hunk.lines.push((kind, shown));
    }
    if omitted > 0 {
        hunks.push(GitHunk { header: format!("… +{omitted}"), lines: Vec::new() });
    }
    hunks
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
