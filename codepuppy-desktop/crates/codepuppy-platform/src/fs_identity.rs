//! The real directory a path names and the `(device, inode)` it has now. Directory-write approval
//! compares this identity before and after the user decides, so a directory swapped for a symlink
//! in between is refused. Reading it follows every symlink and changes nothing.

use std::io;
use std::path::{Path, PathBuf};

/// A directory as the file system resolves it now.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DirectoryIdentity {
    /// Every symlink resolved; absolute.
    pub canonical: PathBuf,
    pub device: u64,
    pub inode: u64,
}

/// Resolves `path` to its real directory and stats it. A path that is missing, unreadable or not
/// a directory is an error; on a platform without a stable `(device, inode)` the identity is
/// unavailable rather than guessed.
pub fn directory_identity(path: &Path) -> io::Result<DirectoryIdentity> {
    let canonical = std::fs::canonicalize(path)?;
    let metadata = std::fs::metadata(&canonical)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotADirectory, "not a directory"));
    }
    let (device, inode) = identity_of(&metadata)?;
    Ok(DirectoryIdentity { canonical, device, inode })
}

/// A regular file found strictly inside a directory, both resolved to their real paths.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ContainedFile {
    /// The real directory `relative` was resolved against.
    pub root: PathBuf,
    /// The real path of the file; strictly below `root`.
    pub file: PathBuf,
    /// Its size in bytes now.
    pub bytes: u64,
}

/// Why a path does not name a regular file inside a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainmentError {
    /// The directory or the file does not exist.
    Missing,
    /// The path is absolute, empty, the directory itself, or its symlinks lead out of it.
    Outside,
    /// The real path names a directory, FIFO, socket or device.
    NotAFile,
    /// Resolving or stating failed otherwise.
    Io(io::ErrorKind),
}

fn io_refusal(error: &io::Error) -> ContainmentError {
    if error.kind() == io::ErrorKind::NotFound { ContainmentError::Missing } else { ContainmentError::Io(error.kind()) }
}

/// Resolves `relative` below `root`, following every symlink, and returns it only when the real
/// file is a regular file strictly inside the real `root`; each refusal names its reason.
pub fn resolve_contained_file(root: &Path, relative: &Path) -> Result<ContainedFile, ContainmentError> {
    if relative.is_absolute() || relative.as_os_str().is_empty() {
        return Err(ContainmentError::Outside);
    }
    let root = std::fs::canonicalize(root).map_err(|error| io_refusal(&error))?;
    let file = std::fs::canonicalize(root.join(relative)).map_err(|error| io_refusal(&error))?;
    if file == root || !file.starts_with(&root) {
        return Err(ContainmentError::Outside);
    }
    let metadata = std::fs::metadata(&file).map_err(|error| io_refusal(&error))?;
    if !metadata.is_file() {
        return Err(ContainmentError::NotAFile);
    }
    Ok(ContainedFile { root, file, bytes: metadata.len() })
}

/// Resolves `relative` below `root`, following every symlink, and returns it only when the real
/// file is a regular file strictly inside the real `root`. A path whose symlinks lead out of the
/// directory, the directory itself or anything that is not a regular file is an error.
pub fn contained_file(root: &Path, relative: &Path) -> io::Result<ContainedFile> {
    resolve_contained_file(root, relative).map_err(|refusal| match refusal {
        ContainmentError::Missing => io::Error::from(io::ErrorKind::NotFound),
        ContainmentError::Outside | ContainmentError::NotAFile => {
            io::Error::new(io::ErrorKind::PermissionDenied, "not a file inside the directory")
        }
        ContainmentError::Io(kind) => io::Error::from(kind),
    })
}

/// The `(device, inode)` of an open or stated file; `None` where the platform has none.
pub(crate) fn file_identity(metadata: &std::fs::Metadata) -> Option<(u64, u64)> {
    identity_of(metadata).ok()
}

#[cfg(unix)]
fn identity_of(metadata: &std::fs::Metadata) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn identity_of(_metadata: &std::fs::Metadata) -> io::Result<(u64, u64)> {
    // The volume serial and file index are not exposed on stable Rust: no identity, no grant.
    Err(io::Error::new(io::ErrorKind::Unsupported, "no stable directory identity on this platform"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_symlink_resolves_to_its_target_and_a_swap_changes_the_identity() {
        let root = std::env::temp_dir().join(format!("cp-fs-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let real = root.join("real");
        let other = root.join("other");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let through_link = directory_identity(&link).unwrap();
        let direct = directory_identity(&real).unwrap();
        assert_eq!(through_link, direct);
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        let swapped = directory_identity(&link).unwrap();
        assert_ne!((swapped.device, swapped.inode), (direct.device, direct.inode));
        assert!(directory_identity(&root.join("missing")).is_err());
        let file = root.join("file");
        std::fs::write(&file, b"x").unwrap();
        assert!(directory_identity(&file).is_err(), "a file is not a directory target");

        let inside = contained_file(&real, Path::new("note.txt"));
        assert!(inside.is_err(), "a missing file is refused");
        std::fs::write(real.join("note.txt"), b"hello").unwrap();
        let found = contained_file(&root.join("link").join(".."), Path::new("real/note.txt")).unwrap();
        assert_eq!(found.bytes, 5);
        std::os::unix::fs::symlink(&file, real.join("escape")).unwrap();
        assert!(contained_file(&real, Path::new("escape")).is_err(), "a symlink out of the directory is refused");
        assert!(contained_file(&real, Path::new("../file")).is_err());
        assert!(contained_file(&real, Path::new("")).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
