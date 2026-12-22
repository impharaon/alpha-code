//! File-system adapters of three domain needs: the workspace's real-path resolution
//! ([`WorkspaceFsPorts`]), the preview's bounded read of a granted workspace file
//! ([`PreviewReadPort`]) and the permission domain's re-stat of a directory-write target.
//!
//! Every read follows symlinks and changes nothing. A preview read re-resolves the granted file
//! inside its authorised root when it opens it and checks that the opened file is still the one it
//! resolved, so a symlink or rename swapped in after authorisation reads nothing.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_permissions::directory_fence::{DirectoryStat, DirectoryStatFailure};
use codepuppy_preview::{MAX_PREVIEW_BYTES, PreviewReadError, PreviewReadPort, ReadGrant};
use codepuppy_workspace::WorkspaceFsPorts;

use crate::fs_identity::{ContainmentError, directory_identity, file_identity, resolve_contained_file};

/// Default bytes per preview chunk.
pub const DEFAULT_PREVIEW_CHUNK_BYTES: usize = 64 * 1024;

/// A real path as the contracts spell directories: UTF-8, with the Windows `\\?\` verbatim prefix
/// of a drive path removed. `None` for anything else (non-UTF-8, UNC shares).
fn canonical_text(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    Some(text.strip_prefix("\\\\?\\").filter(|rest| !rest.starts_with("UNC\\")).unwrap_or(text).to_owned())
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
        let text = canonical_text(&identity.canonical).ok_or(StorageFailure::Other)?;
        CanonicalDirectory::new(text).map_err(|_| StorageFailure::Other)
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
            let text = canonical_text(&identity.canonical).ok_or(DirectoryStatFailure::Unreadable)?;
            let canonical_dir = CanonicalDirectory::new(text).map_err(|_| DirectoryStatFailure::Unreadable)?;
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

impl PreviewReadPort for PlatformPreviewReader {
    fn read_chunks(&self, grant: &ReadGrant) -> Result<Vec<Vec<u8>>, PreviewReadError> {
        // Only a workspace file carries a location; any other grant names no root to read below.
        let location = grant.location.as_ref().ok_or(PreviewReadError::NotContained)?;
        let root = Path::new(location.root.as_str());
        let authorised = Path::new(&location.real_path);
        let relative = authorised.strip_prefix(root).map_err(|_| PreviewReadError::NotContained)?;
        let contained = resolve_contained_file(root, relative).map_err(|refusal| match refusal {
            ContainmentError::Missing => PreviewReadError::NotFound,
            ContainmentError::Outside => PreviewReadError::NotContained,
            ContainmentError::NotAFile => PreviewReadError::NotAFile,
            ContainmentError::Io(_) => PreviewReadError::Io,
        })?;
        // A link anywhere on the path now leads to another file than the one authorised.
        if contained.file != contained.root.join(relative) {
            return Err(PreviewReadError::NotContained);
        }
        if contained.bytes > self.ceiling {
            return Err(PreviewReadError::TooLarge);
        }
        let mut file = File::open(&contained.file).map_err(|error| match error.kind() {
            ErrorKind::NotFound => PreviewReadError::NotFound,
            _ => PreviewReadError::Io,
        })?;
        let opened = file.metadata().map_err(|_| PreviewReadError::Io)?;
        let resolved = std::fs::metadata(&contained.file).map_err(|_| PreviewReadError::NotFound)?;
        if !opened.is_file() {
            return Err(PreviewReadError::NotAFile);
        }
        // Swapped between the containment check and the open.
        if file_identity(&opened) != file_identity(&resolved) {
            return Err(PreviewReadError::NotContained);
        }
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
