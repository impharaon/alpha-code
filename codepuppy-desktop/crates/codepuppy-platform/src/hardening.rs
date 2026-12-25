//! Owner-only permissions, directory durability, and platform file-exchange primitives (E2, R4, I-45).

use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use codepuppy_workspace::COMMIT_WINBAK_PREFIX;

/// Owner Rights well-known SID: grants full control to the file owner only.
const OWNER_RIGHTS_GRANT: &str = "*S-1-3-4:(F)";

/// `REPLACEFILE_IGNORE_MERGE_ERRORS | REPLACEFILE_IGNORE_ACL_ERRORS` for Windows `ReplaceFileW`.
const WINDOWS_REPLACEFILE_IGNORE_MERGE_ERRORS: u32 = 0x0000_0002;
const WINDOWS_REPLACEFILE_IGNORE_ACL_ERRORS: u32 = 0x0000_0004;

/// `icacls` arguments that remove inherited entries and leave the owner as the only grantee.
/// Built on every target so the command shape is testable away from Windows.
pub fn windows_owner_only_acl_args(path: &Path) -> Vec<OsString> {
    vec![
        path.as_os_str().to_os_string(),
        OsString::from("/inheritance:r"),
        OsString::from("/grant:r"),
        OsString::from(OWNER_RIGHTS_GRANT),
    ]
}

/// Flags passed to Windows `ReplaceFileW`: merge metadata/ACLs on NTFS while not failing on volumes
/// or security contexts that do not permit ACL rewrites.
pub const fn windows_replace_flags() -> u32 {
    WINDOWS_REPLACEFILE_IGNORE_MERGE_ERRORS | WINDOWS_REPLACEFILE_IGNORE_ACL_ERRORS
}

/// Sibling backup path given to Windows `ReplaceFileW` so it never drops the displaced target and
/// hands us the exact replaced bytes to inspect. Derived deterministically from `replacement` so
/// crash recovery finds and reclaims it if the process dies between `ReplaceFileW` and backup rename.
pub fn windows_backup_path(replacement: &Path) -> Option<PathBuf> {
    let name = replacement.file_name()?.to_str()?;
    Some(replacement.parent()?.join(format!("{COMMIT_WINBAK_PREFIX}{name}")))
}

/// Classification of a Win32 error code returned by `ReplaceFileW`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowsReplaceError {
    TargetMissing,
    Unsupported,
    Occupied,
    /// `ERROR_UNABLE_TO_REMOVE_REPLACED` (1175) or `ERROR_UNABLE_TO_MOVE_REPLACEMENT` (1176):
    /// with a backup name provided, both target and replacement retain their original names.
    UnchangedFailure,
    /// `ERROR_UNABLE_TO_MOVE_REPLACEMENT_2` (1177): target was renamed to backup while replacement
    /// was not moved into place; caller must attempt exclusive restore from backup.
    MovedToBackupOnly,
    Other,
}

/// Classifies a Win32 `GetLastError()` code from `ReplaceFileW`. Built on every target for testing.
pub const fn classify_windows_replace_error(code: u32) -> WindowsReplaceError {
    match code {
        // ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND
        2 | 3 => WindowsReplaceError::TargetMissing,
        // ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED | ERROR_CALL_NOT_IMPLEMENTED
        1 | 50 | 120 => WindowsReplaceError::Unsupported,
        // ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION
        5 | 32 | 33 => WindowsReplaceError::Occupied,
        // ERROR_UNABLE_TO_REMOVE_REPLACED | ERROR_UNABLE_TO_MOVE_REPLACEMENT
        1175 | 1176 => WindowsReplaceError::UnchangedFailure,
        // ERROR_UNABLE_TO_MOVE_REPLACEMENT_2
        1177 => WindowsReplaceError::MovedToBackupOnly,
        _ => WindowsReplaceError::Other,
    }
}

/// Restricts a file to the current user (`0600` on Unix, owner-only DACL on Windows).
pub fn restrict_file_to_owner(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(windows)]
    {
        apply_windows_owner_only(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Err(io::Error::from(ErrorKind::Unsupported))
    }
}

/// Whether the file `metadata` is of can be run. Windows goes by its name instead.
pub(crate) fn is_executable(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        false
    }
}

/// Lets a file be run by whoever may read it.
pub fn make_executable(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(path)?.permissions();
        let mode = permissions.mode();
        permissions.set_mode(mode | (mode & 0o444) >> 2);
        std::fs::set_permissions(path, permissions)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Restricts a directory to the current user (`0700` on Unix, owner-only DACL on Windows).
pub fn restrict_directory_to_owner(directory: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(windows)]
    {
        apply_windows_owner_only(directory)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = directory;
        Err(io::Error::from(ErrorKind::Unsupported))
    }
}

#[cfg(windows)]
fn apply_windows_owner_only(path: &Path) -> io::Result<()> {
    let status = std::process::Command::new("icacls")
        .args(windows_owner_only_acl_args(path))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if status.success() { Ok(()) } else { Err(io::Error::from(ErrorKind::PermissionDenied)) }
}

#[cfg(target_os = "macos")]
fn is_macos_rename_unsupported(error: &io::Error) -> bool {
    // Darwin `<sys/errno.h>`: EINVAL=22, ENOTSUP=45, ENOSYS=78, EOPNOTSUPP=102.
    matches!(error.raw_os_error(), Some(22 | 45 | 78 | 102))
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn macos_rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::{CString, c_char, c_int, c_uint};
    use std::os::unix::ffi::OsStrExt;

    /// `<stdio.h>` on Darwin: fail with `EEXIST` if destination already exists.
    const RENAME_EXCL: c_uint = 0x0000_0004;
    const EEXIST: i32 = 17;

    unsafe extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }

    let from_c = CString::new(from.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(ErrorKind::InvalidInput, "source path contains NUL"))?;
    let to_c = CString::new(to.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(ErrorKind::InvalidInput, "destination path contains NUL"))?;
    // SAFETY: both `from_c` and `to_c` are valid NUL-terminated POSIX path strings.
    if unsafe { renamex_np(from_c.as_ptr(), to_c.as_ptr(), RENAME_EXCL) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(EEXIST) {
        return Err(io::Error::new(ErrorKind::AlreadyExists, error));
    }
    if is_macos_rename_unsupported(&error) {
        return Err(io::Error::new(ErrorKind::Unsupported, error));
    }
    Err(error)
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows_replace {
    use std::ffi::c_void;
    use std::io::{self, ErrorKind};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::time::Duration;

    use super::{WindowsReplaceError, classify_windows_replace_error, windows_backup_path, windows_replace_flags};

    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    const ERROR_ALREADY_EXISTS: i32 = 183;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReplaceFileW(
            lp_replaced_file_name: *const u16,
            lp_replacement_file_name: *const u16,
            lp_backup_file_name: *const u16,
            dw_replace_flags: u32,
            lp_exclude: *const c_void,
            lp_reserved: *const c_void,
        ) -> i32;
        fn MoveFileExW(lp_existing_file_name: *const u16, lp_new_file_name: *const u16, dw_flags: u32) -> i32;
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> *mut c_void;
        fn GetExitCodeProcess(h_process: *mut c_void, lp_exit_code: *mut u32) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    /// Moves `from` to `to` only when nothing currently exists at `to` (`MoveFileExW` with flags = 0).
    pub(super) fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
        let from_w = wide(from);
        let to_w = wide(to);
        // SAFETY: both pointers are NUL-terminated UTF-16 strings; flags=0 refuses to overwrite `to`.
        let ok = unsafe { MoveFileExW(from_w.as_ptr(), to_w.as_ptr(), 0) };
        if ok != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_ALREADY_EXISTS) {
            return Err(io::Error::new(ErrorKind::AlreadyExists, error));
        }
        Err(error)
    }

    /// Replaces `other` with `one` via `ReplaceFileW` using a sibling backup name, then moves the
    /// displaced backup into `one` so caller receives the exact displaced bytes at `one`.
    pub(super) fn exchange(one: &Path, other: &Path) -> io::Result<()> {
        let backup = windows_backup_path(one)
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "replacement path has no parent or UTF-8 name"))?;
        let other_w = wide(other);
        let one_w = wide(one);
        let backup_w = wide(&backup);
        // SAFETY: all three path pointers are NUL-terminated UTF-16 strings; excluded/reserved are null.
        let ok = unsafe {
            ReplaceFileW(
                other_w.as_ptr(),
                one_w.as_ptr(),
                backup_w.as_ptr(),
                windows_replace_flags(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if ok != 0 {
            let mut last_error = io::Error::other("replace backup retry exhausted");
            for attempt in 0..8 {
                match rename_exclusive(&backup, one) {
                    Ok(()) => return Ok(()),
                    Err(error)
                        if attempt < 7
                            && matches!(
                                error.raw_os_error(),
                                Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION | ERROR_ACCESS_DENIED)
                            ) =>
                    {
                        last_error = error;
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    Err(error) => {
                        last_error = error;
                        break;
                    }
                }
            }
            return Err(io::Error::other(format!(
                "file-commit-uncertain: replaced target but could not reclaim backup {}: {last_error}",
                backup.display()
            )));
        }
        let error = io::Error::last_os_error();
        let code = error.raw_os_error().and_then(|raw| u32::try_from(raw).ok()).unwrap_or(0);
        match classify_windows_replace_error(code) {
            WindowsReplaceError::TargetMissing => Err(io::Error::new(ErrorKind::NotFound, error)),
            WindowsReplaceError::Unsupported => Err(io::Error::new(ErrorKind::Unsupported, error)),
            WindowsReplaceError::Occupied => Err(io::Error::new(ErrorKind::PermissionDenied, error)),
            WindowsReplaceError::UnchangedFailure => {
                let _ = std::fs::remove_file(&backup);
                Err(error)
            }
            WindowsReplaceError::MovedToBackupOnly => match rename_exclusive(&backup, other) {
                Ok(()) => Err(error),
                Err(restore_err) if restore_err.kind() == ErrorKind::AlreadyExists => {
                    let _ = std::fs::remove_file(&backup);
                    Err(io::Error::new(ErrorKind::AlreadyExists, error))
                }
                Err(restore_err) => Err(io::Error::other(format!(
                    "file-commit-uncertain: ReplaceFileW 1177 ({error}); restore failed ({restore_err})"
                ))),
            },
            WindowsReplaceError::Other => Err(error),
        }
    }

    pub(super) fn is_process_alive(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;
        // SAFETY: Win32 handle queried and immediately closed when non-null.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return false;
        }
        let mut code: u32 = 0;
        // SAFETY: `handle` is live and `code` is a valid writable `u32`.
        let queried = unsafe { GetExitCodeProcess(handle, &mut code) } != 0;
        // SAFETY: closing the owned handle returned by `OpenProcess`.
        unsafe { CloseHandle(handle) };
        queried && code == STILL_ACTIVE
    }
}

/// Has the files `one` and `other` of one volume change places in one step, so that whoever takes one's place holds
/// what it had until then. Not every file system can; unsupported volumes return [`ErrorKind::Unsupported`].
///
/// - macOS: `renamex_np(RENAME_SWAP)`.
/// - Windows: `ReplaceFileW` with a sibling backup name moved into `one` (not run on Windows in this repo).
pub fn exchange(one: &Path, other: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        match rune_update::tx::macos::renamex_swap(one, other) {
            Ok(()) => Ok(()),
            Err(error) if is_macos_rename_unsupported(&error) => Err(io::Error::new(ErrorKind::Unsupported, error)),
            Err(error) => Err(error),
        }
    }
    #[cfg(windows)]
    {
        windows_replace::exchange(one, other)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (one, other);
        Err(io::Error::from(ErrorKind::Unsupported))
    }
}

/// Atomically moves `from` to `to` only when nothing exists at `to` (`AlreadyExists` if taken;
/// `Unsupported` when the volume does not support exclusive rename).
pub(crate) fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos_rename_exclusive(from, to)
    }
    #[cfg(windows)]
    {
        windows_replace::rename_exclusive(from, to)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (from, to);
        Err(io::Error::from(ErrorKind::Unsupported))
    }
}

/// Whether OS process `pid` is currently running on this host.
pub(crate) fn is_process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        use std::ffi::c_int;
        const EPERM: i32 = 1;
        #[allow(unsafe_code)]
        unsafe extern "C" {
            fn kill(pid: c_int, sig: c_int) -> c_int;
        }
        let Ok(raw) = c_int::try_from(pid) else {
            return false;
        };
        if raw <= 0 {
            return false;
        }
        // SAFETY: `kill(pid, 0)` sends no signal and only probes process existence.
        #[allow(unsafe_code)]
        let rc = unsafe { kill(raw, 0) };
        rc == 0 || io::Error::last_os_error().raw_os_error() == Some(EPERM)
    }
    #[cfg(windows)]
    {
        windows_replace::is_process_alive(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

/// Makes a completed rename inside `directory` durable.
pub fn sync_directory(directory: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(directory)?.sync_all()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(directory)?
            .sync_all()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = directory;
        Err(io::Error::from(ErrorKind::Unsupported))
    }
}

/// Whether `path` is accessible to its owner only. `None` where the mode cannot be inspected
/// through the standard library (Windows DACLs).
pub fn owner_only_effective(path: &Path) -> io::Result<Option<bool>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)?.permissions().mode();
        Ok(Some(mode & 0o077 == 0))
    }
    #[cfg(not(unix))]
    {
        let _ = std::fs::metadata(path)?;
        Ok(None)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn windows_acl_command_removes_inheritance_and_grants_owner_only() {
        let args = windows_owner_only_acl_args(Path::new("C:/u/settings.tmp"));
        let text: Vec<String> = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
        assert_eq!(text, ["C:/u/settings.tmp", "/inheritance:r", "/grant:r", "*S-1-3-4:(F)"]);
    }

    #[test]
    fn windows_replace_helpers_classify_errors_and_build_sibling_backup_path() {
        assert_eq!(windows_replace_flags(), 0x0000_0006);
        assert_eq!(
            windows_backup_path(Path::new("/repo/.codepuppy-stage-1-2")),
            Some(PathBuf::from("/repo/.codepuppy-winbak-.codepuppy-stage-1-2"))
        );
        assert_eq!(classify_windows_replace_error(2), WindowsReplaceError::TargetMissing);
        assert_eq!(classify_windows_replace_error(50), WindowsReplaceError::Unsupported);
        assert_eq!(classify_windows_replace_error(32), WindowsReplaceError::Occupied);
        assert_eq!(classify_windows_replace_error(1176), WindowsReplaceError::UnchangedFailure);
        assert_eq!(classify_windows_replace_error(1177), WindowsReplaceError::MovedToBackupOnly);
    }

    #[test]
    fn file_restriction_leaves_owner_only_access() {
        let dir = std::env::temp_dir().join(format!("cp-platform-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secret.tmp");
        let file = std::fs::File::create(&path).unwrap();
        restrict_file_to_owner(&path).unwrap();
        if let Some(owner_only) = owner_only_effective(&path).unwrap() {
            assert!(owner_only);
        }
        sync_directory(&dir).unwrap();
        drop(file);
        if cfg!(target_os = "macos") {
            let other = dir.join("other.tmp");
            assert_eq!(exchange(&path, &other).unwrap_err().kind(), ErrorKind::NotFound);
            std::fs::write(&other, "other").unwrap();
            exchange(&path, &other).unwrap();
            let now = [&path, &other].map(|file| std::fs::read_to_string(file).unwrap());
            assert_eq!(now, ["other", ""], "they have changed places");
            assert_eq!(rename_exclusive(&path, &other).unwrap_err().kind(), ErrorKind::AlreadyExists);
            let free = dir.join("free.tmp");
            rename_exclusive(&path, &free).unwrap();
            assert_eq!(std::fs::read_to_string(&free).unwrap(), "other");
        }
        assert!(is_process_alive(std::process::id()));
        assert!(!is_process_alive(0));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
