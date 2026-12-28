//! The real directory a path names and the `(device, inode)` it has now. Directory-write approval
//! compares this identity before and after the user decides, so a directory swapped for a symlink
//! in between is refused. Reading it follows every symlink and changes nothing.
//!
//! Real paths are spelled plainly on Windows (`C:\repo`, `\\server\share`), never with the verbatim
//! prefix `canonicalize` returns there, so they compare equal to the paths users and contracts hold.

use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use codepuppy_contracts::primitives::{Sha256Digest, Sha256Hasher};

/// A directory as the file system resolves it now.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DirectoryIdentity {
    /// Every symlink resolved; absolute.
    pub canonical: PathBuf,
    pub device: u64,
    pub inode: u64,
}

/// Resolves `path` to its real directory and stats it. A path that is missing, unreadable or not
/// a directory is an error. On Unix the identity is the device and inode; on Windows it is derived
/// from the real path and the creation time (see `identity_of_path`).
pub fn directory_identity(path: &Path) -> io::Result<DirectoryIdentity> {
    let canonical = canonical_path(path)?;
    // Not followed: a link swapped in for the resolved directory is not that directory.
    let metadata = std::fs::symlink_metadata(&canonical)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotADirectory, "not a directory"));
    }
    let (device, inode) = identity_of(&canonical, &metadata)?;
    Ok(DirectoryIdentity { canonical, device, inode })
}

/// The real path of `path`, every symlink resolved, in its plain spelling.
pub(crate) fn canonical_path(path: &Path) -> io::Result<PathBuf> {
    let real = std::fs::canonicalize(path)?;
    Ok(real.to_str().and_then(plain_spelling).map_or(real, PathBuf::from))
}

/// The plain spelling of a Windows verbatim path: `\\?\C:\repo` is `C:\repo` and
/// `\\?\UNC\server\share` is `\\server\share`. `None` when `text` is not a verbatim drive or share
/// path, or when Windows would read the plain spelling as another file.
fn plain_spelling(text: &str) -> Option<String> {
    let rest = text.strip_prefix(r"\\?\")?;
    let (plain, names) = match rest.strip_prefix(r"UNC\") {
        Some(share) => (format!(r"\\{share}"), share),
        None => {
            let names = rest.strip_prefix(|drive: char| drive.is_ascii_alphabetic())?.strip_prefix(r":\")?;
            (rest.to_owned(), names)
        }
    };
    names.split('\\').all(|name| !changes_without_the_verbatim_prefix(name)).then_some(plain)
}

/// Windows drops trailing dots and spaces from a plain path's names and reads device names as
/// devices in any directory; only the verbatim spelling reaches files with such names.
fn changes_without_the_verbatim_prefix(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ').to_ascii_uppercase();
    let numbered = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    name.ends_with(['.', ' '])
        || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || numbered.is_some_and(|number| number.len() == 1 && number.bytes().all(|byte| byte.is_ascii_digit()))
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
    /// Which file it is, for `open_contained_file`.
    identity: (u64, u64),
}

impl ContainedFile {
    /// Whether it can be read now.
    pub fn check_readable(&self) -> Result<(), ContainmentError> {
        open_contained_file(self).map(drop)
    }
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

impl From<io::Error> for ContainmentError {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::NotFound { Self::Missing } else { Self::Io(error.kind()) }
    }
}

/// Resolves `relative` below `root`, following every symlink, and returns it only when the real
/// file is a regular file strictly inside the real `root`; each refusal names its reason.
pub fn resolve_contained_file(root: &Path, relative: &Path) -> Result<ContainedFile, ContainmentError> {
    if relative.is_absolute() || relative.as_os_str().is_empty() {
        return Err(ContainmentError::Outside);
    }
    let root = canonical_path(root)?;
    let file = canonical_path(&root.join(relative))?;
    if file == root || !file.starts_with(&root) {
        return Err(ContainmentError::Outside);
    }
    let metadata = std::fs::symlink_metadata(&file)?;
    if !metadata.is_file() {
        return Err(ContainmentError::NotAFile);
    }
    let identity = identity_of(&file, &metadata)?;
    Ok(ContainedFile { root, file, bytes: metadata.len(), identity })
}

/// Opens the file `contained` resolved to and returns it with the metadata of the open handle. It
/// is refused as [`ContainmentError::Outside`] when a link now stands on its real path or another
/// file took its place, so what is read is always the file that was checked.
pub(crate) fn open_contained_file(contained: &ContainedFile) -> Result<(File, Metadata), ContainmentError> {
    let path = &contained.file;
    let still_real = || canonical_path(path).map(|real| real == *path);
    let file = open_refusing_links(path).map_err(|error| {
        // Each system reports a refused link with an error of its own; the path tells them apart.
        if matches!(still_real(), Ok(false)) { ContainmentError::Outside } else { error.into() }
    })?;
    let opened = file.metadata()?;
    // Where opening refuses only a link at the end of the path, a linked parent shows here.
    if !still_real()? {
        return Err(ContainmentError::Outside);
    }
    if !opened.is_file() {
        return Err(ContainmentError::NotAFile);
    }
    if identity_of(path, &opened)? != contained.identity {
        return Err(ContainmentError::Outside);
    }
    Ok((file, opened))
}

/// The revision of the regular file at `path`: the SHA-256 of its content when it is at most
/// `digest_up_to` bytes, otherwise its [`stat_revision`].
pub fn file_revision(path: &Path, digest_up_to: u64) -> io::Result<Sha256Digest> {
    let canonical = canonical_path(path)?;
    let mut file = open_refusing_links(&canonical)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"));
    }
    if metadata.len() <= digest_up_to {
        let mut hasher = Sha256Hasher::new();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = match file.read(&mut buffer) {
                Ok(0) => return Ok(hasher.finalize()),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            hasher.update(&buffer[..read]);
        }
    }
    stat_revision(&canonical, &metadata)
}

#[cfg(test)]
thread_local! {
    static TEST_WITHOUT_CTIME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether [`stat_revision`] includes an independent kernel inode-change timestamp (`ctime`) that
/// advances on every in-place write even when `mtime` is restored.
pub(crate) fn has_ctime_stamp() -> bool {
    #[cfg(test)]
    if TEST_WITHOUT_CTIME.with(std::cell::Cell::get) {
        return false;
    }
    cfg!(unix)
}

#[cfg(test)]
pub(crate) fn without_ctime_in_tests<R>(run: impl FnOnce() -> R) -> R {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_WITHOUT_CTIME.with(|flag| flag.set(false));
        }
    }
    TEST_WITHOUT_CTIME.with(|flag| flag.set(true));
    let _reset = Reset;
    run()
}

/// The revision of the regular file `canonical` by what the system says of it, without a look at its content: a
/// SHA-256 over its file identity, length, modification time, and (on macOS/Linux) inode change time (`ctime` with
/// nanoseconds, which no user program can roll back via `cp -p`, `rsync -t`, or `touch -r`).
///
/// Windows: Rust's `std::os::windows::fs::MetadataExt` exposes only creation/access/write time, not NTFS ChangeTime
/// (`ctime`), so `ctime` is NOT included in `stat_revision` on Windows.
pub(crate) fn stat_revision(canonical: &Path, metadata: &Metadata) -> io::Result<Sha256Digest> {
    let (device, inode) = identity_of(canonical, metadata)?;
    let modified = metadata.modified()?;
    let (mtime_sign, mtime_sec, mtime_nsec) = match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(since) => ('+', since.as_secs(), since.subsec_nanos()),
        Err(before) => {
            let diff = before.duration();
            ('-', diff.as_secs(), diff.subsec_nanos())
        }
    };
    #[cfg(unix)]
    let stamp = if has_ctime_stamp() {
        use std::os::unix::fs::MetadataExt;
        format!(
            "stat:v2:{device}:{inode}:{}:{mtime_sign}{mtime_sec}:{mtime_nsec}:{}:{}",
            metadata.len(),
            metadata.ctime(),
            metadata.ctime_nsec()
        )
    } else {
        format!("stat:v1:{device}:{inode}:{}:{mtime_sign}{mtime_sec}:{mtime_nsec}", metadata.len())
    };
    #[cfg(not(unix))]
    let stamp = {
        // Windows: `std::os::windows::fs::MetadataExt` does not expose NTFS ChangeTime (`ctime`), so `ctime` is not
        // included here on Windows.
        format!("stat:v1:{device}:{inode}:{}:{mtime_sign}{mtime_sec}:{mtime_nsec}", metadata.len())
    };
    Ok(Sha256Digest::hash_bytes(stamp.as_bytes()))
}

/// Reads and hashes the regular file `path` in chunks ONLY if its current [`stat_revision`] (including Unix `ctime`)
/// matches `expected_stamp` both before and after reading.
///
/// Used by `WorkspaceGit::put_back` to turn a drawn-list metadata stamp into a content digest before
/// `WorkspaceFileStore::commit_file` swaps/renames the file (because `renamex_swap` and `rename` advance the
/// displaced inode's `st_ctime` on macOS/Linux).
pub(crate) fn digest_if_stamp_matches(path: &Path, expected_stamp: &Sha256Digest) -> io::Result<Option<Sha256Digest>> {
    let link_meta = std::fs::symlink_metadata(path)?;
    if !link_meta.is_file() || link_meta.file_type().is_symlink() {
        return Ok(None);
    }
    let canonical = canonical_path(path)?;
    let mut file = open_refusing_links(&canonical)?;
    let before = file.metadata()?;
    if !before.is_file() || &stat_revision(path, &before)? != expected_stamp {
        return Ok(None);
    }
    let mut hasher = Sha256Hasher::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hasher.update(&buffer[..read]);
    }
    let after = file.metadata()?;
    let after_link = std::fs::symlink_metadata(path)?;
    if after_link.file_type().is_symlink() || &stat_revision(path, &after)? != expected_stamp {
        return Ok(None);
    }
    Ok(Some(hasher.finalize()))
}

/// The size and digest of the regular file `relative` below `root` as it is now, read in pieces:
/// it may be larger than memory. A link that leads out of `root` is refused.
pub fn digest_contained_file(root: &Path, relative: &Path) -> Result<(u64, Sha256Digest), ContainmentError> {
    let (mut file, _) = open_contained_file(&resolve_contained_file(root, relative)?)?;
    let (mut hasher, mut bytes) = (Sha256Hasher::new(), 0u64);
    let mut piece = vec![0u8; 256 * 1024];
    loop {
        let read = match file.read(&mut piece) {
            Ok(0) => return Ok((bytes, hasher.finalize())),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        hasher.update(&piece[..read]);
        bytes = bytes.saturating_add(read as u64);
    }
}

/// Opens `path` for reading without following a link, as far as this system can refuse one, and
/// on macOS without waiting for the writer of a FIFO.
fn open_refusing_links(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        /// `<sys/fcntl.h>`: a link at any component of the path fails the open.
        const O_NOFOLLOW_ANY: i32 = 0x2000_0000;
        const O_NONBLOCK: i32 = 0x0000_0004;
        options.custom_flags(O_NOFOLLOW_ANY | O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        /// Opens a link itself instead of its target; the link is then not a regular file.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path)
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

/// Which file or directory `metadata`, read at the real path `canonical`, describes.
#[cfg(unix)]
pub(crate) fn identity_of(_canonical: &Path, metadata: &Metadata) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Ok((metadata.dev(), metadata.ino()))
}

/// Which file or directory `metadata`, read at the real path `canonical`, describes.
#[cfg(windows)]
pub(crate) fn identity_of(canonical: &Path, metadata: &Metadata) -> io::Result<(u64, u64)> {
    use std::os::windows::fs::MetadataExt;
    Ok(identity_of_path(canonical, metadata.creation_time()))
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn identity_of(_canonical: &Path, _metadata: &Metadata) -> io::Result<(u64, u64)> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "no stable directory identity on this platform"))
}

/// The Windows identity. Stable Rust reads no volume serial or file index there and this crate
/// calls no unsafe API, so the real path stands for the location (a link swapped in at any
/// component leads to another real path) and the creation time for the object at it (a directory
/// or file created in its place has its own).
#[cfg(any(windows, test))]
fn identity_of_path(canonical: &Path, created: u64) -> (u64, u64) {
    let digest = crate::crypto::sha256(canonical.as_os_str().as_encoded_bytes());
    let location = digest.as_bytes().iter().take(8).fold(0, |value, byte| (value << 8) | u64::from(*byte));
    (location, created)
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

    #[cfg(unix)]
    #[test]
    fn a_file_is_digested_whole_in_pieces_and_only_from_inside_the_folder() {
        let root = std::env::temp_dir().join(format!("cp-fs-digest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("kept/sub")).unwrap();
        // Longer than one piece, and not a whole number of them.
        let bytes: Vec<u8> = (0..600_001u32).map(|at| (at % 251) as u8).collect();
        std::fs::write(root.join("kept/sub/model.bin"), &bytes).unwrap();
        std::fs::write(root.join("outside.bin"), b"outside").unwrap();
        std::os::unix::fs::symlink(root.join("outside.bin"), root.join("kept/link.bin")).unwrap();
        let digest = |relative: &str| digest_contained_file(&root.join("kept"), Path::new(relative));
        assert_eq!(digest("sub/model.bin").unwrap(), (600_001, Sha256Digest::hash_bytes(&bytes)));
        assert_eq!(digest("absent.bin").unwrap_err(), ContainmentError::Missing);
        assert_eq!(digest("sub").unwrap_err(), ContainmentError::NotAFile);
        assert_eq!(digest("link.bin").unwrap_err(), ContainmentError::Outside);
        assert_eq!(digest("../outside.bin").unwrap_err(), ContainmentError::Outside);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Every replacement lands between the containment check and the open.
    #[cfg(unix)]
    #[test]
    fn a_file_replaced_after_it_was_checked_is_never_opened() {
        let base = std::env::temp_dir().join(format!("cp-fs-toctou-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("root/sub")).unwrap();
        std::fs::create_dir_all(base.join("elsewhere")).unwrap();
        std::fs::write(base.join("elsewhere/note.txt"), b"secret").unwrap();
        let root = canonical_path(&base.join("root")).unwrap();
        let note = root.join("sub/note.txt");
        let check = || {
            std::fs::write(&note, b"checked").unwrap();
            resolve_contained_file(&root, Path::new("sub/note.txt")).unwrap()
        };
        let refusal = |contained: &ContainedFile| open_contained_file(contained).map(|_| ()).unwrap_err();
        assert_eq!(open_contained_file(&check()).unwrap().1.len(), 7);

        // Another file moved over it.
        let checked = check();
        std::fs::write(root.join("other.txt"), b"other").unwrap();
        std::fs::rename(root.join("other.txt"), &note).unwrap();
        assert_eq!(refusal(&checked), ContainmentError::Outside);

        // A link in its place, even to the checked file itself.
        let checked = check();
        std::fs::rename(&note, root.join("moved.txt")).unwrap();
        std::os::unix::fs::symlink(root.join("moved.txt"), &note).unwrap();
        assert_eq!(refusal(&checked), ContainmentError::Outside);
        std::fs::remove_file(&note).unwrap();

        // A FIFO in its place is not a file, and opening it does not wait for a writer.
        #[cfg(target_os = "macos")]
        {
            let checked = check();
            std::fs::remove_file(&note).unwrap();
            assert!(std::process::Command::new("/usr/bin/mkfifo").arg(&note).status().unwrap().success());
            assert_eq!(refusal(&checked), ContainmentError::NotAFile);
            std::fs::remove_file(&note).unwrap();
            assert_eq!(refusal(&checked), ContainmentError::Missing);
        }

        // Its directory replaced by a link out of the root.
        let checked = check();
        std::fs::rename(root.join("sub"), root.join("sub.moved")).unwrap();
        std::os::unix::fs::symlink(base.join("elsewhere"), root.join("sub")).unwrap();
        assert_eq!(refusal(&checked), ContainmentError::Outside);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn windows_verbatim_paths_are_spelled_plainly_unless_that_names_another_file() {
        for (verbatim, plain) in [
            (r"\\?\C:\repo", r"C:\repo"),
            (r"\\?\C:\", r"C:\"),
            (r"\\?\d:\Users\a b\.config\com10", r"d:\Users\a b\.config\com10"),
            (r"\\?\UNC\server\share", r"\\server\share"),
            (r"\\?\UNC\server\share\repo", r"\\server\share\repo"),
        ] {
            assert_eq!(plain_spelling(verbatim).as_deref(), Some(plain));
        }
        for kept in [
            r"C:\repo",
            r"\\server\share",
            "/Users/a",
            r"\\?\Volume{0b1c}\repo",
            r"\\?\GLOBALROOT\Device\X",
            r"\\?\C:\repo.\src",
            r"\\?\C:\repo \src",
            r"\\?\C:\repo\aux",
            r"\\?\C:\repo\Com1.txt",
            r"\\?\UNC\server\share\nul .log",
        ] {
            assert_eq!(plain_spelling(kept), None, "{kept}");
        }
    }

    #[test]
    fn the_windows_identity_changes_with_the_real_path_and_with_the_object_at_it() {
        let repo = identity_of_path(Path::new(r"C:\repo"), 133_000_000_000_000_000);
        assert_eq!(repo, identity_of_path(Path::new(r"C:\repo"), 133_000_000_000_000_000));
        assert_ne!(repo, identity_of_path(Path::new(r"C:\other"), 133_000_000_000_000_000), "a link swapped in");
        assert_ne!(repo, identity_of_path(Path::new(r"C:\repo"), 133_000_000_000_000_001), "created in its place");
    }

    #[cfg(unix)]
    #[test]
    fn file_revision_hashes_content_up_to_limit_and_uses_stat_identity_above_it() {
        use std::time::{Duration, SystemTime};

        let root = std::env::temp_dir().join(format!("cp-fs-revision-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let small = root.join("small.txt");
        std::fs::write(&small, b"hello").unwrap();
        assert_eq!(file_revision(&small, 16).unwrap(), Sha256Digest::hash_bytes(b"hello"));

        let large = root.join("large.bin");
        let t1 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let t2 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_100);
        std::fs::write(&large, b"0123456789abcdef0123").unwrap();
        File::options().write(true).open(&large).unwrap().set_modified(t1).unwrap();
        let r1 = file_revision(&large, 8).unwrap();
        assert_ne!(r1, Sha256Digest::hash_bytes(b"0123456789abcdef0123"));
        assert_eq!(file_revision(&large, 8).unwrap(), r1);

        // Length change
        std::fs::write(&large, b"0123456789abcdef01234").unwrap();
        File::options().write(true).open(&large).unwrap().set_modified(t1).unwrap();
        let r_len = file_revision(&large, 8).unwrap();
        assert_ne!(r_len, r1);

        // Modification time change
        File::options().write(true).open(&large).unwrap().set_modified(t2).unwrap();
        let r_mtime = file_revision(&large, 8).unwrap();
        assert_ne!(r_mtime, r_len);

        // Identity change with identical length and mtime
        let other = root.join("other.bin");
        std::fs::write(&other, b"0123456789abcdef01234").unwrap();
        File::options().write(true).open(&other).unwrap().set_modified(t2).unwrap();
        std::fs::rename(&other, &large).unwrap();
        let r_id = file_revision(&large, 8).unwrap();
        assert_ne!(r_id, r_mtime);

        assert!(file_revision(&root, 16).is_err(), "directories are refused");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Same-length in-place overwrite whose mtime is restored (`cp -p`, `rsync -t`, `touch -r`)
    /// keeps identical `(dev, ino, len, mtime)`; on Unix `stat_revision` must still change via `ctime`.
    #[cfg(unix)]
    #[test]
    fn stat_revision_catches_same_length_overwrite_with_mtime_restored() {
        use std::io::Write;
        use std::time::{Duration, SystemTime};

        let root = std::env::temp_dir().join(format!("cp-fs-ctime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file_path = root.join("same-len.bin");
        let fixed_mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        std::fs::write(&file_path, b"0123456789abcdef").unwrap();
        File::options().write(true).open(&file_path).unwrap().set_modified(fixed_mtime).unwrap();
        let before_meta = std::fs::symlink_metadata(&file_path).unwrap();
        let before = stat_revision(&file_path, &before_meta).unwrap();

        std::thread::sleep(Duration::from_millis(5));
        let mut f = File::options().write(true).open(&file_path).unwrap();
        f.write_all(b"FEDCBA9876543210").unwrap();
        f.sync_all().unwrap();
        f.set_modified(fixed_mtime).unwrap();
        drop(f);

        let after_meta = std::fs::symlink_metadata(&file_path).unwrap();
        assert_eq!(before_meta.len(), after_meta.len());
        assert_eq!(before_meta.modified().unwrap(), after_meta.modified().unwrap());
        let after = stat_revision(&file_path, &after_meta).unwrap();
        assert_ne!(after, before, "same-length overwrite with restored mtime must change stat_revision via ctime");
        assert_eq!(std::fs::read(&file_path).unwrap(), b"FEDCBA9876543210");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Real exFAT image measurement: verifies exFAT's 10 ms timestamp quantum and lack of independent
    /// `ctime` (`st_ctime == st_mtime`), proving what `stat_revision` can and cannot detect there.
    #[cfg(target_os = "macos")]
    #[test]
    fn exfat_coarse_timestamp_measurement_and_stamp_blind_spot() {
        use std::io::Write;
        use std::os::unix::fs::MetadataExt;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        fn run_bounded(mut cmd: Command, limit: Duration) -> bool {
            cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            let Ok(mut child) = cmd.spawn() else { return false };
            let deadline = Instant::now() + limit;
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => return status.success(),
                    Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return false;
                    }
                }
            }
        }

        struct ExfatImage {
            root: PathBuf,
            dmg: PathBuf,
            mount: PathBuf,
        }
        impl Drop for ExfatImage {
            fn drop(&mut self) {
                for force in [false, true] {
                    let mut cmd = Command::new("/usr/bin/hdiutil");
                    cmd.args(["detach", "-quiet"]);
                    if force {
                        cmd.arg("-force");
                    }
                    cmd.arg(&self.mount);
                    if run_bounded(cmd, Duration::from_secs(30)) {
                        break;
                    }
                }
                let _ = std::fs::remove_file(&self.dmg);
                let _ = std::fs::remove_dir_all(&self.root);
            }
        }

        let root = std::env::temp_dir().join(format!("cp-exfat-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mount = root.join("mnt");
        let dmg = root.join("coarse.dmg");
        std::fs::create_dir_all(&mount).unwrap();
        let img = ExfatImage { root, dmg: dmg.clone(), mount: mount.clone() };
        let mut create = Command::new("/usr/bin/hdiutil");
        create.args(["create", "-quiet", "-size", "8m", "-fs", "ExFAT", "-volname", "CPEXST", "-ov"]).arg(&dmg);
        assert!(run_bounded(create, Duration::from_secs(30)), "hdiutil create failed");
        let mut attach = Command::new("/usr/bin/hdiutil");
        attach.args(["attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint"]).arg(&mount).arg(&dmg);
        assert!(run_bounded(attach, Duration::from_secs(30)), "hdiutil attach failed");

        let probe = img.mount.join("probe.txt");
        std::fs::write(&probe, b"00000").unwrap();
        let mut mtimes: Vec<i128> = Vec::new();
        let mut all_ctime_eq_mtime = true;
        let deadline = Instant::now() + Duration::from_secs(15);
        for i in 0..40u32 {
            assert!(Instant::now() < deadline, "exFAT probe exceeded time limit");
            let mut f = File::options().write(true).open(&probe).unwrap();
            f.write_all(format!("{i:05}").as_bytes()).unwrap();
            f.flush().unwrap();
            drop(f);
            let meta = std::fs::symlink_metadata(&probe).unwrap();
            let m_ns = i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
            let c_ns = i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec());
            if c_ns != m_ns {
                all_ctime_eq_mtime = false;
            }
            mtimes.push(m_ns);
            std::thread::sleep(Duration::from_millis(2));
        }
        mtimes.sort_unstable();
        mtimes.dedup();
        let min_step_ns = mtimes.windows(2).map(|w| w[1] - w[0]).min().expect("multiple ticks observed");
        // macOS exFAT stores timestamps in 10 ms increments and mirrors mtime as ctime (no independent ctime).
        assert!(min_step_ns >= 10_000_000, "expected >= 10 ms exFAT step, got {min_step_ns} ns");
        assert_eq!(min_step_ns % 10_000_000, 0, "expected multiple of 10 ms exFAT step, got {min_step_ns} ns");
        assert!(all_ctime_eq_mtime, "exFAT on macOS has no independent ctime (mirrors mtime)");

        // Blind spot: same-length in-place overwrite with mtime restored yields identical stat_revision on exFAT.
        let mut f1 = File::options().write(true).open(&probe).unwrap();
        f1.write_all(b"11111").unwrap();
        drop(f1);
        let meta1 = std::fs::symlink_metadata(&probe).unwrap();
        let stamp1 = stat_revision(&probe, &meta1).unwrap();
        let saved_mtime = meta1.modified().unwrap();

        std::thread::sleep(Duration::from_millis(25));
        let mut f2 = File::options().write(true).open(&probe).unwrap();
        f2.write_all(b"22222").unwrap();
        f2.set_modified(saved_mtime).unwrap();
        drop(f2);
        let meta2 = std::fs::symlink_metadata(&probe).unwrap();
        assert_eq!(
            stat_revision(&probe, &meta2).unwrap(),
            stamp1,
            "exFAT lacks independent ctime: same-length in-place overwrite with restored mtime keeps identical stamp"
        );
        assert_eq!(std::fs::read(&probe).unwrap(), b"22222");

        // Beyond the 10 ms quantum (without restoring mtime), or on any length change, stat_revision DOES change.
        std::thread::sleep(Duration::from_millis(25));
        let mut f3 = File::options().write(true).open(&probe).unwrap();
        f3.write_all(b"33333").unwrap();
        drop(f3);
        let meta3 = std::fs::symlink_metadata(&probe).unwrap();
        assert_ne!(stat_revision(&probe, &meta3).unwrap(), stamp1, "write > 10 ms later advances exFAT stamp");
        assert_eq!(std::fs::read(&probe).unwrap(), b"33333");
    }
}
