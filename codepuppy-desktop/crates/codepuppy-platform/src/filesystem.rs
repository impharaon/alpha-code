//! File-system adapters of the workspace, preview and permission domains: the workspace's real-path
//! resolution ([`WorkspaceFsPorts`]), its bounded file tree and the files an edit reads
//! ([`FolderFilesPort`]) and git changes ([`WorkspaceGit`]), the preview's bounded read of a granted workspace file ([`PreviewReadPort`]),
//! the read of a file pinned to a prompt ([`read_pinned_file`]), of a file or folder the user names to
//! import it ([`read_named_file`], [`read_folder`]) and the permission domain's re-stat of a
//! directory-write target. All of them wait for the disk: none belongs on the thread that draws.
//!
//! Every read follows symlinks and changes nothing, and nothing outside the workspace's real
//! directory is listed, read, staged or reverted. A preview read re-resolves the granted file
//! when it opens it: the authorised root must still be the real directory it was, the file must
//! still resolve to the authorised path below it, and the file opened must be the one resolved. A
//! symlink or rename swapped in at any point after authorisation reads nothing.

use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashSet};
use std::ffi::OsStr;
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{ChildStdout, ExitStatus};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::{RevisionToken, Sha256Hasher};
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_permissions::directory_fence::{DirectoryStat, DirectoryStatFailure};
use codepuppy_preview::{MAX_PREVIEW_BYTES, PreviewReadError, PreviewReadPort, ReadGrant};
use codepuppy_workspace::{
    COMMIT_ASIDE_PREFIX, COMMIT_INTENT_PREFIX, COMMIT_STAGE_PREFIX, COMMIT_WINBAK_PREFIX, CommitAction, CommitIntent,
    CommitMachine, CommitOutcome, CommitSlot, CommitStepResult, ExchangeResult, ExpectedTarget, FOLDER_ENTRIES,
    FileFailure, FolderFilesPort, FolderGitPort, GitChange, GitChangeKind, GitError, GitHunk, GitLineKind,
    MoveAsideResult, ObjectFacts, ObjectIdentity, ObjectKind, PlaceFreeResult, RecoveryAction, RecoveryMachine,
    TREE_ROWS, TargetState, TreeLimits, TreeRow, TreeRowKind, WorkspaceFsPorts,
};

use crate::fs_identity::{
    ContainedFile, ContainmentError, canonical_path, directory_identity, identity_of, open_contained_file,
    resolve_contained_file,
};
use crate::hardening::{exchange, is_executable, is_process_alive, make_executable, sync_directory};
use crate::process::{ManagedChild, ProcessSpec};
use crate::system::new_file::place_where_free;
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

    fn process_alive(&self, pid: u32) -> Option<bool> {
        Some(is_process_alive(pid))
    }

    fn place_where_free(&self, from: &Path, to: &Path) -> Option<PlaceFreeResult> {
        Some(run_git_place_free(from, to))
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

/// Reads granted workspace files in chunks, never more than its ceiling.
#[derive(Clone, Copy, Debug)]
pub struct PlatformPreviewReader {
    chunk_bytes: usize,
    ceiling: u64,
}

impl Default for PlatformPreviewReader {
    fn default() -> Self {
        Self::new(DEFAULT_PREVIEW_CHUNK_BYTES)
    }
}

impl PlatformPreviewReader {
    /// A reader delivering `chunk_bytes` per chunk (at least one byte) up to [`MAX_PREVIEW_BYTES`].
    pub const fn new(chunk_bytes: usize) -> Self {
        Self { chunk_bytes: if chunk_bytes == 0 { 1 } else { chunk_bytes }, ceiling: MAX_PREVIEW_BYTES }
    }

    /// Lowers the largest file this reader opens; never above [`MAX_PREVIEW_BYTES`].
    pub const fn with_ceiling(mut self, ceiling: u64) -> Self {
        self.ceiling = if ceiling < MAX_PREVIEW_BYTES { ceiling } else { MAX_PREVIEW_BYTES };
        self
    }

    pub const fn ceiling(&self) -> u64 {
        self.ceiling
    }
}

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

impl PreviewReadPort for PlatformPreviewReader {
    fn read_chunks(&self, grant: &ReadGrant) -> Result<Vec<Vec<u8>>, PreviewReadError> {
        // Only a workspace file carries a location; any other grant names no root to read below.
        let location = grant.location.as_ref().ok_or(PreviewReadError::NotContained)?;
        let root = Path::new(location.root.as_str());
        let authorised = Path::new(&location.real_path);
        let relative = authorised.strip_prefix(root).map_err(|_| PreviewReadError::NotContained)?;
        // The authorised root was a real path. If it now leads elsewhere, containment in that other
        // directory proves nothing.
        if canonical_path(root).map_err(unread)? != root {
            return Err(PreviewReadError::NotContained);
        }
        let contained = resolve_contained_file(root, relative)?;
        // A link anywhere on the path now leads to another file than the one authorised.
        if contained.root != root || contained.file != authorised {
            return Err(PreviewReadError::NotContained);
        }
        if contained.bytes > self.ceiling {
            return Err(PreviewReadError::TooLarge);
        }
        let (mut file, opened) = open_contained_file(&contained)?;
        if opened.len() > self.ceiling {
            return Err(PreviewReadError::TooLarge);
        }
        let mut chunks = Vec::new();
        let mut total: u64 = 0;
        loop {
            let mut chunk = vec![0u8; self.chunk_bytes];
            let mut filled = 0;
            while filled < chunk.len() {
                match file.read(&mut chunk[filled..]) {
                    Ok(0) => break,
                    Ok(read) => filled += read,
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(error) => return Err(unread(error)),
                }
            }
            if filled == 0 {
                return Ok(chunks);
            }
            total = total.saturating_add(filled as u64);
            // The file grew past the ceiling while it was read.
            if total > self.ceiling {
                return Err(PreviewReadError::TooLarge);
            }
            chunk.truncate(filled);
            chunks.push(chunk);
        }
    }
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
        Ok(Self { git: installed_git().ok_or(GitError::Missing)?, root })
    }

    /// Every changed file of the workspace, by path.
    pub fn changes(&self) -> Result<Vec<GitChange>, GitError> {
        self.inside_a_repository()?;
        self.recover_git_dir(Path::new(self.root.as_str()), &exchange);
        let compared = |shown| self.read(&["diff", shown, "-z", "--no-renames", "--relative", "--no-ext-diff"]);
        let mut found = tracked_changes(&compared("--raw")?);
        // Before the lines are counted: what is written meanwhile is then another file than the one that is
        // shown, and stays.
        let mut unread = SEEN_BYTES;
        for change in found.values_mut().filter(|change| change.kind != GitChangeKind::Deleted) {
            change.seen = self.seen(&change.path, &mut unread).0;
        }
        if !found.is_empty() {
            count_lines(&mut found, &compared("--numstat")?);
        }
        let listed = self.read(&["ls-files", "--others", "--exclude-standard", "-z"])?;
        let mut budget = NEW_FILE_BYTES;
        for path in records(&listed).map(str::to_owned) {
            // A folder with a repository of its own is listed with a trailing separator.
            if path.ends_with('/') {
                continue;
            }
            let (seen, content) = self.seen(&path, &mut unread);
            let content = if content.len() as u64 > budget { Vec::new() } else { content };
            budget -= content.len() as u64;
            let ends = content.iter().filter(|byte| **byte == b'\n').count();
            let lines = ends + usize::from(content.last().is_some_and(|last| *last != b'\n'));
            let additions = if content.contains(&0) { 0 } else { u32::try_from(lines).unwrap_or(u32::MAX) };
            let change = GitChange { path: path.clone(), kind: GitChangeKind::Added, additions, deletions: 0, seen };
            found.insert(path, change);
        }
        Ok(found.into_values().collect())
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

    /// Stages the file that was `seen` at `relative`, a deletion included.
    pub fn stage(&self, relative: &str, seen: Option<&RevisionToken>) -> Result<(), GitError> {
        let path = self.contained(relative)?;
        self.inside_a_repository()?;
        self.change(&path, seen, "add")?;
        // Nothing is written over, but git may have read what another program saved meanwhile.
        if self.is_as_seen(&path, seen) { Ok(()) } else { Err(GitError::Changed) }
    }

    /// Puts back what is staged at `relative` in place of the file that was `seen` there. Git refuses a file
    /// it does not know, which is not deleted.
    pub fn revert(&self, relative: &str, seen: Option<&RevisionToken>) -> Result<(), GitError> {
        let path = self.contained(relative)?;
        self.inside_a_repository()?;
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
                self.put_back(&path, seen, mode == b"100755 ")
            }
            // What git keeps of a link or a repository of its own is not the content of a file.
            _ => self.change(&path, seen, "checkout"),
        }
    }

    /// Writes what is staged at `path` beside the file that was `seen` there and commits it through the
    /// single domain [`CommitMachine`] rule (no duplicated swap/rollback/fallback logic, never falls back
    /// to `git checkout`).
    fn put_back(&self, path: &str, seen: Option<&RevisionToken>, runs: bool) -> Result<(), GitError> {
        self.put_back_with(path, seen, runs, exchange)
    }

    fn put_back_with(
        &self,
        path: &str,
        seen: Option<&RevisionToken>,
        runs: bool,
        do_exchange: impl Fn(&Path, &Path) -> std::io::Result<()>,
    ) -> Result<(), GitError> {
        if !self.is_as_seen(path, seen) {
            return Err(GitError::Changed);
        }
        let failed = |error: std::io::Error| match error.kind() {
            ErrorKind::NotFound | ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty => GitError::Changed,
            kind => GitError::NotRun(failure_of(kind)),
        };
        let place = self.place(path);
        let folder = place.parent().ok_or(GitError::Outside)?;
        let target_name = place.file_name().and_then(OsStr::to_str).ok_or(GitError::Outside)?.to_owned();
        if folder.exists() {
            self.recover_git_dir(folder, &do_exchange);
        } else {
            std::fs::create_dir_all(folder).map_err(failed)?;
        }

        let expected = match seen {
            None => {
                if place.symlink_metadata().is_ok_and(|stat| stat.is_dir()) {
                    // Git keeps no folders: an empty one in the place of a deleted file is removed before creating.
                    std::fs::remove_dir(&place).map_err(failed)?;
                }
                ExpectedTarget::Absent
            }
            Some(token) => match self.inspect_git_slot(&place, &place) {
                Ok(TargetState::OtherObject { kind, version: Some(observed) }) if observed == *token => {
                    ExpectedTarget::SeenObject { kind, version: token.clone() }
                }
                _ => ExpectedTarget::Present { version: token.clone(), identity: None },
            },
        };

        let pid = std::process::id();
        let CreatedGitStage { seq, path: staged_path, file, guard: _guard } =
            create_git_stage(folder, pid).map_err(failed)?;
        let staged_name = format!("{COMMIT_STAGE_PREFIX}{pid}-{seq}");
        let aside_name = format!("{COMMIT_ASIDE_PREFIX}{pid}-{seq}");
        let intent_name = format!("{COMMIT_INTENT_PREFIX}{pid}-{seq}");
        let aside_path = folder.join(&aside_name);
        let intent_path = folder.join(&intent_name);

        let staged_ref = format!(":./{path}");
        if let Err(err) = self.write_out(&["cat-file", "--filters", &staged_ref], file) {
            std::fs::remove_file(&staged_path).ok();
            return Err(err);
        }
        if runs && let Err(err) = make_executable(&staged_path) {
            std::fs::remove_file(&staged_path).ok();
            return Err(failed(err));
        }
        if let Err(err) = std::fs::File::open(&staged_path).and_then(|f| f.sync_all()) {
            std::fs::remove_file(&staged_path).ok();
            return Err(failed(err));
        }

        let desired_version = match hash_slot_streaming(&staged_path) {
            Ok(version) => version,
            Err(err) => {
                std::fs::remove_file(&staged_path).ok();
                return Err(GitError::NotRun(err));
            }
        };
        let staged_identity = cfg!(unix)
            .then(|| std::fs::symlink_metadata(&staged_path).ok().and_then(|meta| commit_identity_of(&meta)))
            .flatten();
        let intent = CommitIntent::new(
            pid,
            seq,
            target_name,
            staged_name,
            aside_name,
            &expected,
            &desired_version,
            staged_identity,
        );

        let slot_path = |slot: CommitSlot| -> &Path {
            match slot {
                CommitSlot::Target => &place,
                CommitSlot::Staged => &staged_path,
                CommitSlot::Aside => &aside_path,
            }
        };
        let (mut machine, mut action) = CommitMachine::start(expected, desired_version, staged_identity);
        loop {
            let step = match action {
                CommitAction::Inspect(slot) => {
                    CommitStepResult::Inspected(self.inspect_git_slot(slot_path(slot), &place))
                }
                CommitAction::WriteIntent => CommitStepResult::IntentWritten(write_git_intent(&intent_path, &intent)),
                CommitAction::Exchange => {
                    CommitStepResult::Exchanged(run_git_exchange(&staged_path, &place, &do_exchange))
                }
                CommitAction::MoveTargetToAside => {
                    CommitStepResult::MovedToAside(move_git_to_aside(&place, &aside_path))
                }
                CommitAction::PlaceWhereFree { from } => {
                    CommitStepResult::PlacedWhereFree(run_git_place_free(slot_path(from), &place))
                }
                CommitAction::Remove(slot) => {
                    std::fs::remove_file(slot_path(slot)).ok();
                    CommitStepResult::Removed
                }
                CommitAction::RemoveIntent => {
                    std::fs::remove_file(&intent_path).ok();
                    CommitStepResult::Removed
                }
                CommitAction::SyncDirectory => {
                    CommitStepResult::Synced(sync_directory(folder).map_err(|err| failure_of(err.kind())))
                }
                CommitAction::Finish(outcome) => {
                    return match outcome {
                        CommitOutcome::Saved { .. } => Ok(()),
                        CommitOutcome::Changed { .. } => Err(GitError::Changed),
                        CommitOutcome::Failed(err) => Err(GitError::NotRun(err)),
                        CommitOutcome::Unknown(_) => Err(GitError::NotRun(FileFailure::Device)),
                    };
                }
            };
            action = machine.step(step);
        }
    }

    fn recover_git_dir(&self, folder: &Path, do_exchange: &impl Fn(&Path, &Path) -> std::io::Result<()>) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        let mut intents = Vec::new();
        let mut orphan_temps = Vec::new();
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with(COMMIT_INTENT_PREFIX) {
                intents.push((name, entry.path()));
            } else if name.starts_with(COMMIT_STAGE_PREFIX)
                || name.starts_with(COMMIT_ASIDE_PREFIX)
                || name.starts_with(COMMIT_WINBAK_PREFIX)
            {
                orphan_temps.push((name, entry.path()));
            }
        }
        intents.sort_by(|a, b| a.0.cmp(&b.0));

        let mut handled_temps = HashSet::new();
        for (_, intent_path) in intents {
            let Ok(bytes) = std::fs::read(&intent_path) else {
                continue;
            };
            let Some(intent) = CommitIntent::decode(&bytes) else {
                std::fs::remove_file(&intent_path).ok();
                continue;
            };
            let winbak_name = format!("{COMMIT_WINBAK_PREFIX}{}", intent.staged_name);
            if is_git_commit_live(intent.pid, intent.seq) {
                handled_temps.insert(intent.staged_name);
                handled_temps.insert(intent.aside_name);
                handled_temps.insert(winbak_name);
                continue;
            }
            handled_temps.insert(intent.staged_name.clone());
            handled_temps.insert(intent.aside_name.clone());
            handled_temps.insert(winbak_name.clone());
            let target = folder.join(&intent.target_name);
            let staged = folder.join(&intent.staged_name);
            let aside = folder.join(&intent.aside_name);
            let winbak = folder.join(&winbak_name);
            if staged.symlink_metadata().is_err() && winbak.symlink_metadata().is_ok() {
                std::fs::rename(&winbak, &staged).ok();
            }
            let slot_path = |slot: CommitSlot| -> &Path {
                match slot {
                    CommitSlot::Target => &target,
                    CommitSlot::Staged => &staged,
                    CommitSlot::Aside => &aside,
                }
            };
            let Some((mut machine, mut action)) = RecoveryMachine::start(&intent) else {
                continue;
            };
            loop {
                let step = match action {
                    RecoveryAction::Inspect(slot) => {
                        CommitStepResult::Inspected(self.inspect_git_slot(slot_path(slot), &target))
                    }
                    RecoveryAction::Exchange => {
                        CommitStepResult::Exchanged(run_git_exchange(&staged, &target, do_exchange))
                    }
                    RecoveryAction::PlaceWhereFree { from } => {
                        CommitStepResult::PlacedWhereFree(run_git_place_free(slot_path(from), &target))
                    }
                    RecoveryAction::Remove(slot) => {
                        std::fs::remove_file(slot_path(slot)).ok();
                        CommitStepResult::Removed
                    }
                    RecoveryAction::RemoveIntent => {
                        std::fs::remove_file(&intent_path).ok();
                        CommitStepResult::Removed
                    }
                    RecoveryAction::Finish(_) => break,
                };
                action = machine.step(step);
            }
            std::fs::remove_file(&winbak).ok();
        }
        for (name, path) in orphan_temps {
            if handled_temps.contains(&name) {
                continue;
            }
            if let Some((pid, seq)) = parse_git_temp_owner(&name)
                && !is_git_commit_live(pid, seq)
            {
                std::fs::remove_file(path).ok();
            }
        }
    }

    fn inspect_git_slot(&self, slot: &Path, target_place: &Path) -> Result<TargetState, FileFailure> {
        let stat = match std::fs::symlink_metadata(slot) {
            Ok(stat) => stat,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(TargetState::Absent),
            Err(error) => return Err(failure_of(error.kind())),
        };
        if stat.is_dir() {
            return Ok(TargetState::OtherObject {
                kind: ObjectKind::Directory,
                version: Some(RevisionToken::of_bytes(b"a folder")),
            });
        }
        if stat.file_type().is_symlink() {
            let target = slot.read_link().map_err(|error| failure_of(error.kind()))?;
            let says = target.into_os_string().into_encoded_bytes();
            let version = RevisionToken::of_bytes(&[b"a link to ", &*says].concat());
            return Ok(TargetState::OtherObject { kind: ObjectKind::Symlink, version: Some(version) });
        }
        if !stat.is_file() {
            return Ok(TargetState::OtherObject { kind: ObjectKind::Other, version: None });
        }
        let stamp =
            format!("a file {:?} {} {:?}", identity_of(target_place, &stat).ok(), stat.len(), stat.modified().ok());
        let stamp_token = RevisionToken::of_bytes(stamp.as_bytes());
        let identity = commit_identity_of(&stat);
        if stat.len() > SEEN_BYTES {
            return Ok(TargetState::RegularFile { identity, version: stamp_token, fallback_version: None });
        }
        let version = hash_slot_streaming(slot)?;
        Ok(TargetState::RegularFile { identity, version, fallback_version: Some(stamp_token) })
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
        if seen.is_none() {
            // The deletion of a file is staged also when a folder has taken its place.
            return self.place(path).symlink_metadata().map_or(true, |stat| stat.is_dir());
        }
        // It may have been listed after so many others that it was not read.
        [SEEN_BYTES, 0].iter_mut().any(|unread| self.seen(path, unread).0.as_ref() == seen)
    }

    /// What lies at `path` now, and its bytes while `unread` lasts. A link counts as what it says, as for git.
    fn seen(&self, path: &str, unread: &mut u64) -> (Option<RevisionToken>, Vec<u8>) {
        let place = self.place(path);
        let Ok(stat) = place.symlink_metadata() else { return (None, Vec::new()) };
        // A repository of its own.
        if stat.is_dir() {
            return (Some(RevisionToken::of_bytes(b"a folder")), Vec::new());
        }
        if let Ok(target) = place.read_link() {
            let says = target.into_os_string().into_encoded_bytes();
            return (Some(RevisionToken::of_bytes(&[b"a link to ", &*says].concat())), says);
        }
        if stat.len() <= *unread
            && let Ok(bytes) = read_pinned_file(&self.root, path, *unread)
        {
            *unread -= bytes.len() as u64;
            return (Some(RevisionToken::of_bytes(&bytes)), bytes);
        }
        let stamp = format!("a file {:?} {} {:?}", identity_of(&place, &stat).ok(), stat.len(), stat.modified().ok());
        (Some(RevisionToken::of_bytes(stamp.as_bytes())), Vec::new())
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
        if status.success() && printed.starts_with(b"true") { Ok(()) } else { Err(GitError::NoRepository) }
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
        take: impl FnOnce(ChildStdout) -> T + Send + 'static,
    ) -> Result<(ExitStatus, Option<T>), GitError> {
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
        let mut child = ManagedChild::spawn(&spec).map_err(failed)?;
        drop(child.take_stdin());
        let answer = child.take_stdout().map(|pipe| thread::spawn(move || take(pipe)));
        // Read so that git never waits for it, and shown nowhere.
        let complaint = child.take_stderr().map(|pipe| thread::spawn(move || read_at_most(pipe, 0)));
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
        if let Some(complaint) = complaint {
            complaint.join().ok();
        }
        Ok((status, answer.and_then(|answer| answer.join().ok())))
    }
}

/// The git the user installed, run in the folder it is asked about.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlatformFolderGit;

static NEXT_GIT_COMMIT_SEQ: AtomicU64 = AtomicU64::new(1);

fn active_git_commits() -> &'static Mutex<HashSet<u64>> {
    static ACTIVE: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(HashSet::new()))
}

struct ActiveGitCommitGuard(u64);

impl ActiveGitCommitGuard {
    fn acquire(seq: u64) -> Self {
        active_git_commits().lock().unwrap_or_else(PoisonError::into_inner).insert(seq);
        Self(seq)
    }
}

impl Drop for ActiveGitCommitGuard {
    fn drop(&mut self) {
        active_git_commits().lock().unwrap_or_else(PoisonError::into_inner).remove(&self.0);
    }
}

fn is_git_commit_live(pid: u32, seq: u64) -> bool {
    if pid == std::process::id() {
        return active_git_commits().lock().unwrap_or_else(PoisonError::into_inner).contains(&seq);
    }
    is_process_alive(pid)
}

fn parse_git_temp_owner(name: &str) -> Option<(u32, u64)> {
    let trimmed = name.strip_prefix(COMMIT_WINBAK_PREFIX).unwrap_or(name);
    let rest = trimmed.strip_prefix(COMMIT_STAGE_PREFIX).or_else(|| trimmed.strip_prefix(COMMIT_ASIDE_PREFIX))?;
    let (pid, seq) = rest.split_once('-')?;
    Some((pid.parse().ok()?, seq.parse().ok()?))
}

struct CreatedGitStage {
    seq: u64,
    path: PathBuf,
    file: std::fs::File,
    guard: ActiveGitCommitGuard,
}

fn create_git_stage(folder: &Path, pid: u32) -> std::io::Result<CreatedGitStage> {
    for _ in 0..64 {
        let seq = NEXT_GIT_COMMIT_SEQ.fetch_add(1, Ordering::Relaxed);
        let guard = ActiveGitCommitGuard::acquire(seq);
        let path = folder.join(format!("{COMMIT_STAGE_PREFIX}{pid}-{seq}"));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok(CreatedGitStage { seq, path, file, guard }),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::other("could not allocate temporary git commit file"))
}

fn hash_slot_streaming(path: &Path) -> Result<RevisionToken, FileFailure> {
    let mut file = std::fs::File::open(path).map_err(|err| failure_of(err.kind()))?;
    let mut hasher = Sha256Hasher::new();
    let mut chunk = vec![0u8; 256 * 1024];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => return Ok(RevisionToken::from_digest(hasher.finalize())),
            Ok(read) => hasher.update(&chunk[..read]),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(failure_of(err.kind())),
        }
    }
}

fn write_git_intent(path: &Path, intent: &CommitIntent) -> Result<(), FileFailure> {
    let mut file =
        std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|err| failure_of(err.kind()))?;
    let res = file.write_all(&intent.encode()).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = res {
        std::fs::remove_file(path).ok();
        return Err(failure_of(err.kind()));
    }
    Ok(())
}

fn run_git_exchange(
    staged: &Path,
    target: &Path,
    do_exchange: &impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> ExchangeResult {
    match do_exchange(staged, target) {
        Ok(()) => ExchangeResult::Swapped,
        Err(err) if err.kind() == ErrorKind::NotFound => ExchangeResult::TargetMissing,
        Err(err) if err.kind() == ErrorKind::Unsupported => ExchangeResult::Unsupported,
        Err(err) if err.to_string().contains("file-commit-uncertain") => ExchangeResult::Unknown,
        Err(err) => ExchangeResult::Failed(failure_of(err.kind())),
    }
}

fn move_git_to_aside(target: &Path, aside: &Path) -> MoveAsideResult {
    if aside.symlink_metadata().is_ok() {
        return MoveAsideResult::Failed(FileFailure::Device);
    }
    match std::fs::rename(target, aside) {
        Ok(()) => MoveAsideResult::Moved,
        Err(err) if err.kind() == ErrorKind::NotFound => MoveAsideResult::TargetMissing,
        Err(err) => MoveAsideResult::Failed(failure_of(err.kind())),
    }
}

fn run_git_place_free(from: &Path, to: &Path) -> PlaceFreeResult {
    match place_where_free(from, to) {
        Ok(kind) => PlaceFreeResult::Placed(kind),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => PlaceFreeResult::AlreadyExists,
        Err(err) => PlaceFreeResult::Failed(failure_of(err.kind())),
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
        WorkspaceGit::new(root.clone())?.revert(path, seen)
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
fn installed_git() -> Option<PathBuf> {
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

/// The records of a `-z` listing; one that is not UTF-8 names no path the contracts can carry.
fn records(printed: &[u8]) -> impl Iterator<Item = &str> {
    printed
        .split(|byte| *byte == 0)
        .filter_map(|record| std::str::from_utf8(record).ok())
        .filter(|text| !text.is_empty())
}

/// The files of `git diff --raw -z --no-renames`: `:mode mode id id STATUS`, then the path, for each.
fn tracked_changes(printed: &[u8]) -> BTreeMap<String, GitChange> {
    let mut found: BTreeMap<String, GitChange> = BTreeMap::new();
    let mut records = records(printed);
    while let Some(raw) = records.next() {
        let Some(path) = records.next() else { break };
        let kind = match raw.rsplit(' ').next().and_then(|status| status.chars().next()) {
            Some('A') => GitChangeKind::Added,
            Some('D') => GitChangeKind::Deleted,
            _ => GitChangeKind::Modified,
        };
        let change = GitChange { path: path.to_owned(), kind, additions: 0, deletions: 0, seen: None };
        // A conflicted file is reported a second time.
        found.entry(path.to_owned()).or_insert(change);
    }
    found
}

/// Enters what `git diff --numstat -z --no-renames` says about the files in `found`: `added TAB deleted TAB path`
/// for each, with `-` for bytes that are no text.
fn count_lines(found: &mut BTreeMap<String, GitChange>, printed: &[u8]) {
    for record in records(printed) {
        let mut fields = record.splitn(3, '\t');
        let mut count = || fields.next().and_then(|count| count.parse().ok()).unwrap_or(0);
        let (additions, deletions) = (count(), count());
        if let Some(change) = fields.next().and_then(|path| found.get_mut(path)) {
            (change.additions, change.deletions) = (additions, deletions);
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
