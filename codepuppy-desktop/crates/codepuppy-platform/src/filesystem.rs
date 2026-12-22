//! File-system adapters of three domain needs: the workspace's real-path resolution
//! ([`WorkspaceFsPorts`]), the preview's bounded read of a granted workspace file
//! ([`PreviewReadPort`]) and the permission domain's re-stat of a directory-write target.
//!
//! Every read follows symlinks and changes nothing. A preview read re-resolves the granted file
//! when it opens it: the authorised root must still be the real directory it was, the file must
//! still resolve to the authorised path below it, and the file opened must be the one resolved. A
//! symlink or rename swapped in at any point after authorisation reads nothing.

use std::io::{ErrorKind, Read};
use std::path::Path;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_permissions::directory_fence::{DirectoryStat, DirectoryStatFailure};
use codepuppy_preview::{MAX_PREVIEW_BYTES, PreviewReadError, PreviewReadPort, ReadGrant};
use codepuppy_workspace::WorkspaceFsPorts;

use crate::fs_identity::{
    ContainmentError, canonical_path, directory_identity, open_contained_file, resolve_contained_file,
};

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
            Ok(DirectoryStat { canonical_dir, device_id: identity.device, inode_id: identity.inode })
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Err(DirectoryStatFailure::Missing),
        Err(_) => Err(DirectoryStatFailure::Unreadable),
    }
}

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

fn read_refusal(refusal: ContainmentError) -> PreviewReadError {
    match refusal {
        ContainmentError::Missing => PreviewReadError::NotFound,
        ContainmentError::Outside => PreviewReadError::NotContained,
        ContainmentError::NotAFile => PreviewReadError::NotAFile,
        ContainmentError::Io(_) => PreviewReadError::Io,
    }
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
        if canonical_path(root).map_err(|error| read_refusal(error.into()))? != root {
            return Err(PreviewReadError::NotContained);
        }
        let contained = resolve_contained_file(root, relative).map_err(read_refusal)?;
        // A link anywhere on the path now leads to another file than the one authorised.
        if contained.root != root || contained.file != authorised {
            return Err(PreviewReadError::NotContained);
        }
        if contained.bytes > self.ceiling {
            return Err(PreviewReadError::TooLarge);
        }
        let (mut file, opened) = open_contained_file(&contained).map_err(read_refusal)?;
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
                    Err(_) => return Err(PreviewReadError::Io),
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
