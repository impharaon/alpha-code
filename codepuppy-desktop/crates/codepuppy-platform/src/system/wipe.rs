//! Opened-root directory wiping for one-click data clear (`ClearLevel::Data`).
//!
//! Before opening or removing anything, [`wipe_owned_root`] and [`wipe_owned_subpath`] check
//! [`RootOwnership::is_of`]. On Unix the root directory is opened once with
//! `O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`, its `(dev, ino)` on the opened file handle
//! is verified against the identity verified before `open`, and every child is enumerated and
//! unlinked strictly relative to that opened directory file descriptor (`fdopendir`, `openat`,
//! `unlinkat`). If another directory stands at the data root path, nothing is deleted.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::RootOwnership;

/// Outcome of wiping a data root or a relative subpath below it through an opened root handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenedRootWipeOutcome {
    /// `removed` top-level target entries went; `remaining` relative paths below `root` stayed.
    Wiped { removed: usize, remaining: Vec<PathBuf> },
    /// Another directory stands at `root` (failed [`RootOwnership::is_of`] or identity swap);
    /// nothing was deleted.
    ForeignRoot,
}

/// Empties `root` after verifying `ownership`, deleting entries relative to the opened root handle. What is at the
/// relative path `keeps` stays with the folders that lead to it, and is not named.
pub fn wipe_owned_root(root: &Path, keeps: Option<&Path>, ownership: Option<&RootOwnership>) -> OpenedRootWipeOutcome {
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return OpenedRootWipeOutcome::Wiped { removed: 0, remaining: Vec::new() };
        }
        Err(_) => {
            return if ownership.is_some() {
                OpenedRootWipeOutcome::ForeignRoot
            } else {
                OpenedRootWipeOutcome::Wiped { removed: 0, remaining: vec![PathBuf::new()] }
            };
        }
        Ok(_) => {}
    }
    if ownership.is_some_and(|owner| !owner.is_of(root)) {
        return OpenedRootWipeOutcome::ForeignRoot;
    }
    imp::wipe_root(root, keeps, ownership)
}

/// Removes `relative` below `root` after verifying `ownership`, walking strictly from the opened
/// root handle.
pub fn wipe_owned_subpath(root: &Path, relative: &Path, ownership: Option<&RootOwnership>) -> OpenedRootWipeOutcome {
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return OpenedRootWipeOutcome::Wiped { removed: 0, remaining: Vec::new() };
        }
        Err(_) => {
            return if ownership.is_some() {
                OpenedRootWipeOutcome::ForeignRoot
            } else {
                OpenedRootWipeOutcome::Wiped { removed: 0, remaining: vec![relative.to_path_buf()] }
            };
        }
        Ok(_) => {}
    }
    if ownership.is_some_and(|owner| !owner.is_of(root)) {
        return OpenedRootWipeOutcome::ForeignRoot;
    }
    imp::wipe_subpath(root, relative, ownership)
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod imp {
    use std::ffi::{CStr, CString, OsStr, c_char, c_int, c_void};
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::os::unix::io::{AsRawFd, RawFd};
    use std::path::{Component, Path, PathBuf};

    use super::OpenedRootWipeOutcome;
    use crate::{RootOwnership, directory_identity};

    #[cfg(target_os = "macos")]
    const O_DIRECTORY: c_int = 0x0010_0000;
    #[cfg(target_os = "macos")]
    const O_NOFOLLOW: c_int = 0x0000_0100;
    #[cfg(target_os = "macos")]
    const O_CLOEXEC: c_int = 0x0100_0000;
    #[cfg(target_os = "macos")]
    const AT_REMOVEDIR: c_int = 0x0080;

    #[cfg(not(target_os = "macos"))]
    const O_DIRECTORY: c_int = 0x0001_0000;
    #[cfg(not(target_os = "macos"))]
    const O_NOFOLLOW: c_int = 0x0002_0000;
    #[cfg(not(target_os = "macos"))]
    const O_CLOEXEC: c_int = 0x0008_0000;
    #[cfg(not(target_os = "macos"))]
    const AT_REMOVEDIR: c_int = 0x0200;

    const O_RDONLY: c_int = 0;
    const DT_UNKNOWN: u8 = 0;
    const DT_DIR: u8 = 4;

    /// `readdir`: the next entry of a folder that is read, or null.
    #[cfg(target_os = "macos")]
    pub(super) type NextEntry = unsafe extern "C" fn(*mut c_void) -> *const Dirent;

    #[cfg(target_os = "macos")]
    #[repr(C)]
    pub(super) struct Dirent {
        d_ino: u64,
        d_seekoff: u64,
        d_reclen: u16,
        d_namlen: u16,
        d_type: u8,
        d_name: [c_char; 1024],
    }

    unsafe extern "C" {
        fn openat(dirfd: c_int, path: *const c_char, oflag: c_int, ...) -> c_int;
        fn unlinkat(dirfd: c_int, path: *const c_char, flags: c_int) -> c_int;
        fn close(fd: c_int) -> c_int;
        #[cfg(target_os = "macos")]
        fn dup(fd: c_int) -> c_int;
        #[cfg(target_os = "macos")]
        fn fdopendir(fd: c_int) -> *mut c_void;
        #[cfg(target_os = "macos")]
        #[cfg_attr(target_arch = "x86_64", link_name = "readdir$INODE64")]
        fn readdir(dirp: *mut c_void) -> *const Dirent;
        #[cfg(target_os = "macos")]
        fn closedir(dirp: *mut c_void) -> c_int;
        #[cfg(target_os = "macos")]
        pub(super) fn __error() -> *mut c_int;
    }

    fn open_verified_root(
        root: &Path,
        ownership: Option<&RootOwnership>,
    ) -> Result<Option<File>, OpenedRootWipeOutcome> {
        let before = match directory_identity(root) {
            Ok(id) => id,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => {
                return Err(if ownership.is_some() {
                    OpenedRootWipeOutcome::ForeignRoot
                } else {
                    OpenedRootWipeOutcome::Wiped { removed: 0, remaining: vec![PathBuf::new()] }
                });
            }
        };
        if ownership.is_some_and(|owner| !owner.is_of(&before.canonical)) {
            return Err(OpenedRootWipeOutcome::ForeignRoot);
        }
        let opened = match OpenOptions::new()
            .read(true)
            .custom_flags(O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
            .open(root)
        {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => {
                return Err(if ownership.is_some() {
                    OpenedRootWipeOutcome::ForeignRoot
                } else {
                    OpenedRootWipeOutcome::Wiped { removed: 0, remaining: vec![PathBuf::new()] }
                });
            }
        };
        let Ok(meta) = opened.metadata() else {
            return Err(OpenedRootWipeOutcome::ForeignRoot);
        };
        if (meta.dev(), meta.ino()) != (before.device, before.inode) {
            return Err(OpenedRootWipeOutcome::ForeignRoot);
        }
        Ok(Some(opened))
    }

    #[cfg(target_os = "macos")]
    fn list_dir_fd(fd: RawFd) -> io::Result<Vec<(CString, PathBuf, u8)>> {
        entries_by(fd, readdir)
    }

    /// The entries of the folder `fd` as `next` gives them.
    #[cfg(target_os = "macos")]
    pub(super) fn entries_by(fd: RawFd, next: NextEntry) -> io::Result<Vec<(CString, PathBuf, u8)>> {
        // SAFETY: `dup` duplicates a valid open directory descriptor owned by the caller.
        let dup_fd = unsafe { dup(fd) };
        if dup_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fdopendir` takes ownership of `dup_fd` on success.
        let dirp = unsafe { fdopendir(dup_fd) };
        if dirp.is_null() {
            let err = io::Error::last_os_error();
            // SAFETY: `fdopendir` failed, so `dup_fd` is still ours to close.
            unsafe {
                close(dup_fd);
            }
            return Err(err);
        }
        let mut entries = Vec::new();
        loop {
            // SAFETY: the place of `errno` of this thread. The end of the folder leaves it as it is.
            unsafe { *__error() = 0 };
            // SAFETY: `dirp` is exclusively owned by this function and closed before returning.
            let entry_ptr = unsafe { next(dirp) };
            if entry_ptr.is_null() {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(0) {
                    // SAFETY: `dirp` was opened by `fdopendir` and is closed exactly once.
                    unsafe { closedir(dirp) };
                    return Err(error);
                }
                break;
            }
            // SAFETY: `readdir` returned a valid non-null pointer into `dirp`'s buffer.
            let (raw_bytes, d_type) = unsafe {
                let d_type = (*entry_ptr).d_type;
                let bytes = CStr::from_ptr((*entry_ptr).d_name.as_ptr()).to_bytes().to_vec();
                (bytes, d_type)
            };
            if raw_bytes == b"." || raw_bytes == b".." {
                continue;
            }
            if let Ok(c_name) = CString::new(raw_bytes.clone()) {
                let path = PathBuf::from(OsStr::from_bytes(&raw_bytes));
                entries.push((c_name, path, d_type));
            }
        }
        // SAFETY: `dirp` was returned by `fdopendir` above and is not used afterwards.
        unsafe {
            closedir(dirp);
        }
        Ok(entries)
    }

    #[cfg(not(target_os = "macos"))]
    fn list_dir_fd(fd: RawFd) -> io::Result<Vec<(CString, PathBuf, u8)>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(format!("/proc/self/fd/{fd}"))? {
            let entry = entry?;
            let name = entry.file_name();
            let raw = name.as_os_str().as_bytes();
            if raw == b"." || raw == b".." {
                continue;
            }
            if let Ok(c_name) = CString::new(raw) {
                entries.push((c_name, PathBuf::from(&name), DT_UNKNOWN));
            }
        }
        Ok(entries)
    }

    fn remove_child_at(
        parent_fd: RawFd,
        c_name: &CStr,
        rel_path: PathBuf,
        d_type: u8,
        keeps: Option<&Path>,
        remaining: &mut Vec<PathBuf>,
    ) -> bool {
        if d_type == DT_DIR || d_type == DT_UNKNOWN {
            // SAFETY: `parent_fd` is an open directory fd and `c_name` is a valid NUL-terminated leaf name.
            let sub_fd = unsafe { openat(parent_fd, c_name.as_ptr(), O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) };
            if sub_fd >= 0 {
                let mut is_empty = true;
                let listed = list_dir_fd(sub_fd);
                match listed {
                    Ok(children) => {
                        for (child_c, child_name, child_type) in children {
                            let child_rel = rel_path.join(child_name);
                            is_empty &= remove_child_at(sub_fd, &child_c, child_rel, child_type, keeps, remaining);
                        }
                    }
                    Err(_) => {
                        remaining.push(rel_path.clone());
                        is_empty = false;
                    }
                }
                // SAFETY: `sub_fd` was opened by `openat` above and is not used after this close.
                unsafe {
                    close(sub_fd);
                }
                if !is_empty {
                    return false;
                }
                // SAFETY: `parent_fd` is valid and `c_name` is a NUL-terminated leaf directory name.
                let rc = unsafe { unlinkat(parent_fd, c_name.as_ptr(), AT_REMOVEDIR) };
                if rc == 0 || io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
                    return true;
                }
                remaining.push(rel_path);
                return false;
            }
            let open_err = io::Error::last_os_error();
            if open_err.kind() == io::ErrorKind::NotFound {
                return true;
            }
            // Symlinks (`ELOOP`) and non-directories (`ENOTDIR`) fall through to plain `unlinkat`.
            let raw_errno = open_err.raw_os_error();
            let is_non_dir = open_err.kind() == io::ErrorKind::NotADirectory || matches!(raw_errno, Some(20 | 40 | 62));
            if !is_non_dir {
                remaining.push(rel_path);
                return false;
            }
        }

        if keeps.is_some_and(|keeps| keeps.starts_with(&rel_path)) {
            return false;
        }
        // SAFETY: `parent_fd` is valid and `c_name` is a NUL-terminated non-directory/symlink leaf name.
        let rc = unsafe { unlinkat(parent_fd, c_name.as_ptr(), 0) };
        if rc == 0 || io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
            true
        } else {
            remaining.push(rel_path);
            false
        }
    }

    pub(super) fn wipe_root(
        root: &Path,
        keeps: Option<&Path>,
        ownership: Option<&RootOwnership>,
    ) -> OpenedRootWipeOutcome {
        let root_file = match open_verified_root(root, ownership) {
            Ok(Some(file)) => file,
            Ok(None) => return OpenedRootWipeOutcome::Wiped { removed: 0, remaining: Vec::new() },
            Err(outcome) => return outcome,
        };
        let root_fd = root_file.as_raw_fd();
        let Ok(children) = list_dir_fd(root_fd) else {
            return OpenedRootWipeOutcome::Wiped { removed: 0, remaining: vec![PathBuf::new()] };
        };
        let mut removed = 0usize;
        let mut remaining = Vec::new();
        for (c_name, rel_name, d_type) in children {
            if remove_child_at(root_fd, &c_name, rel_name, d_type, keeps, &mut remaining) {
                removed += 1;
            }
        }
        drop(root_file);
        OpenedRootWipeOutcome::Wiped { removed, remaining }
    }

    pub(super) fn wipe_subpath(
        root: &Path,
        relative: &Path,
        ownership: Option<&RootOwnership>,
    ) -> OpenedRootWipeOutcome {
        let root_file = match open_verified_root(root, ownership) {
            Ok(Some(file)) => file,
            Ok(None) => return OpenedRootWipeOutcome::Wiped { removed: 0, remaining: Vec::new() },
            Err(outcome) => return outcome,
        };
        let parts: Vec<&OsStr> = relative
            .components()
            .filter_map(|c| match c {
                Component::Normal(part) => Some(part),
                _ => None,
            })
            .collect();
        let Some((&leaf, ancestors)) = parts.split_last() else {
            return OpenedRootWipeOutcome::Wiped { removed: 0, remaining: Vec::new() };
        };

        let mut owned_fds: Vec<RawFd> = Vec::new();
        let mut cur_fd = root_file.as_raw_fd();
        for &dir_part in ancestors {
            let Ok(c_dir) = CString::new(dir_part.as_bytes()) else {
                for fd in owned_fds {
                    // SAFETY: each `fd` in `owned_fds` was opened via `openat` in this loop.
                    unsafe {
                        close(fd);
                    }
                }
                return OpenedRootWipeOutcome::Wiped { removed: 0, remaining: vec![relative.to_path_buf()] };
            };
            // SAFETY: `cur_fd` is valid and `c_dir` is NUL-terminated.
            let next_fd = unsafe { openat(cur_fd, c_dir.as_ptr(), O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) };
            if next_fd < 0 {
                let err = io::Error::last_os_error();
                for fd in owned_fds {
                    // SAFETY: each `fd` in `owned_fds` was opened via `openat` in this loop.
                    unsafe {
                        close(fd);
                    }
                }
                return if err.kind() == io::ErrorKind::NotFound {
                    OpenedRootWipeOutcome::Wiped { removed: 0, remaining: Vec::new() }
                } else {
                    OpenedRootWipeOutcome::Wiped { removed: 0, remaining: vec![relative.to_path_buf()] }
                };
            }
            owned_fds.push(next_fd);
            cur_fd = next_fd;
        }

        let mut remaining = Vec::new();
        let removed = if let Ok(c_leaf) = CString::new(leaf.as_bytes()) {
            usize::from(remove_child_at(cur_fd, &c_leaf, relative.to_path_buf(), DT_UNKNOWN, None, &mut remaining))
        } else {
            remaining.push(relative.to_path_buf());
            0
        };
        for fd in owned_fds {
            // SAFETY: each `fd` in `owned_fds` was opened via `openat` above and is closed once here.
            unsafe {
                close(fd);
            }
        }
        drop(root_file);
        OpenedRootWipeOutcome::Wiped { removed, remaining }
    }
}

#[cfg(not(unix))]
mod imp {
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};

    use super::OpenedRootWipeOutcome;
    use crate::RootOwnership;

    fn remove_tree_relative(base: &Path, rel: &Path, keeps: Option<&Path>, remaining: &mut Vec<PathBuf>) -> bool {
        let full = if rel.as_os_str().is_empty() { base.to_path_buf() } else { base.join(rel) };
        let meta = match fs::symlink_metadata(&full) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return true,
            Err(_) => {
                remaining.push(rel.to_path_buf());
                return false;
            }
        };
        if meta.file_type().is_dir() {
            let children: Vec<_> = match fs::read_dir(&full).and_then(Iterator::collect) {
                Ok(children) => children,
                Err(_) => {
                    remaining.push(rel.to_path_buf());
                    return false;
                }
            };
            let gone = |child: fs::DirEntry| remove_tree_relative(base, &rel.join(child.file_name()), keeps, remaining);
            // Each is tried, whatever became of the one before.
            if children.into_iter().map(gone).filter(|is_gone| !is_gone).count() > 0 {
                return false;
            }
            if fs::remove_dir(&full).is_ok() {
                true
            } else {
                remaining.push(rel.to_path_buf());
                false
            }
        } else if keeps.is_some_and(|keeps| keeps.starts_with(rel)) {
            false
        } else if fs::remove_file(&full).is_ok() {
            true
        } else {
            remaining.push(rel.to_path_buf());
            false
        }
    }

    pub(super) fn wipe_root(
        root: &Path,
        keeps: Option<&Path>,
        ownership: Option<&RootOwnership>,
    ) -> OpenedRootWipeOutcome {
        if ownership.is_some_and(|owner| !owner.is_of(root)) {
            return OpenedRootWipeOutcome::ForeignRoot;
        }
        let entries = match fs::read_dir(root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return OpenedRootWipeOutcome::Wiped { removed: 0, remaining: Vec::new() };
            }
            Err(_) => return OpenedRootWipeOutcome::Wiped { removed: 0, remaining: vec![PathBuf::new()] },
        };
        let mut removed = 0usize;
        let mut remaining = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => {
                    let rel = PathBuf::from(entry.file_name());
                    if remove_tree_relative(root, &rel, keeps, &mut remaining) {
                        removed += 1;
                    }
                }
                Err(_) => remaining.push(PathBuf::new()),
            }
        }
        OpenedRootWipeOutcome::Wiped { removed, remaining }
    }

    pub(super) fn wipe_subpath(
        root: &Path,
        relative: &Path,
        ownership: Option<&RootOwnership>,
    ) -> OpenedRootWipeOutcome {
        if ownership.is_some_and(|owner| !owner.is_of(root)) {
            return OpenedRootWipeOutcome::ForeignRoot;
        }
        // What is only reached through a link is not in this root.
        let is_link = |part: &Path| fs::symlink_metadata(root.join(part)).is_ok_and(|found| found.is_symlink());
        if relative.ancestors().skip(1).any(|folder| !folder.as_os_str().is_empty() && is_link(folder)) {
            return OpenedRootWipeOutcome::Wiped { removed: 0, remaining: vec![relative.to_path_buf()] };
        }
        let mut remaining = Vec::new();
        let removed = usize::from(remove_tree_relative(root, relative, None, &mut remaining));
        OpenedRootWipeOutcome::Wiped { removed, remaining }
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// From the opened root on no link is followed, on the way as little as at the end.
    #[test]
    fn what_is_only_reached_through_a_link_stays_and_is_named() {
        let root = std::env::temp_dir().join(format!("cp-wipe-linked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (inside, elsewhere) = (root.join("root"), root.join("elsewhere"));
        fs::create_dir_all(&inside).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("kept.txt"), b"of somebody else").unwrap();
        std::os::unix::fs::symlink(&elsewhere, inside.join("linked")).unwrap();
        let stays = OpenedRootWipeOutcome::Wiped { removed: 0, remaining: vec!["linked/kept.txt".into()] };
        assert_eq!(wipe_owned_subpath(&inside, Path::new("linked/kept.txt"), None), stays);
        let gone = OpenedRootWipeOutcome::Wiped { removed: 1, remaining: Vec::new() };
        assert_eq!(wipe_owned_subpath(&inside, Path::new("linked"), None), gone);
        assert!(fs::symlink_metadata(inside.join("linked")).is_err());
        assert_eq!(fs::read(elsewhere.join("kept.txt")).unwrap(), b"of somebody else");
        fs::remove_dir_all(&root).unwrap();
    }

    /// A disk that fails while a folder is read gives no entry, as at its end. That is not a folder that has none.
    #[cfg(target_os = "macos")]
    #[test]
    #[allow(unsafe_code)]
    fn a_folder_that_fails_while_it_is_read_is_no_empty_one() {
        use std::os::unix::io::AsRawFd;

        const EIO: i32 = 5;
        unsafe extern "C" fn fails(_: *mut std::ffi::c_void) -> *const imp::Dirent {
            // SAFETY: the place of `errno` of this thread.
            unsafe { *imp::__error() = EIO };
            std::ptr::null()
        }
        let root = std::env::temp_dir().join(format!("cp-wipe-fails-{}", std::process::id()));
        fs::create_dir_all(root.join("left")).unwrap();
        let folder = fs::File::open(&root).unwrap();
        let read = imp::entries_by(folder.as_raw_fd(), fails).map(|entries| entries.len());
        assert_eq!(read.map_err(|error| error.raw_os_error()), Err(Some(EIO)));
        fs::remove_dir_all(&root).unwrap();
    }

    /// What is kept stays with what leads to it, a link there too, and nothing beside it does.
    #[test]
    fn a_root_is_emptied_but_for_what_it_keeps() {
        let root = std::env::temp_dir().join(format!("cp-wipe-keeps-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (inside, elsewhere) = (root.join("root"), root.join("elsewhere"));
        fs::create_dir_all(inside.join("folder/inner")).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        for file in ["one.txt", "folder/two.txt", "folder/note"] {
            fs::write(inside.join(file), b"{}").unwrap();
        }
        let keeps = Some(Path::new("folder/note"));
        let wiped = |removed| OpenedRootWipeOutcome::Wiped { removed, remaining: Vec::new() };
        let names = |folder: &Path| -> Vec<_> {
            fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
        };
        assert_eq!(wipe_owned_root(&inside, keeps, None), wiped(1));
        assert_eq!((names(&inside), names(&inside.join("folder"))), (vec!["folder".into()], vec!["note".into()]));
        assert_eq!(wipe_owned_root(&inside, None, None), wiped(1));
        std::os::unix::fs::symlink(&elsewhere, inside.join("folder")).unwrap();
        assert_eq!((wipe_owned_root(&inside, keeps, None), names(&inside)), (wiped(0), vec!["folder".into()]));
        assert_eq!((wipe_owned_root(&inside, None, None), names(&inside)), (wiped(1), vec![]));
        fs::remove_dir_all(&root).unwrap();
    }
}
