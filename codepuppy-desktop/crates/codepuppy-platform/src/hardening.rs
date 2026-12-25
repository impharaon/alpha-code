//! Owner-only permissions and directory durability for durable writes (E2, R4).

use std::ffi::OsString;
use std::io;
use std::path::Path;

/// Owner Rights well-known SID: grants full control to the file owner only.
const OWNER_RIGHTS_GRANT: &str = "*S-1-3-4:(F)";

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
        Err(io::Error::from(io::ErrorKind::Unsupported))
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
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

#[cfg(windows)]
fn apply_windows_owner_only(path: &Path) -> io::Result<()> {
    let status = std::process::Command::new("icacls")
        .args(windows_owner_only_acl_args(path))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if status.success() { Ok(()) } else { Err(io::Error::from(io::ErrorKind::PermissionDenied)) }
}

/// Has the files `one` and `other` of one volume change places in one step, so that whoever takes one's place holds
/// what it had until then. Not every file system can.
pub fn exchange(one: &Path, other: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        rune_update::tx::macos::renamex_swap(one, other)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (one, other);
        Err(io::Error::from(io::ErrorKind::Unsupported))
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
        Err(io::Error::from(io::ErrorKind::Unsupported))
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
            assert_eq!(exchange(&path, &other).unwrap_err().kind(), io::ErrorKind::NotFound);
            std::fs::write(&other, "other").unwrap();
            exchange(&path, &other).unwrap();
            let now = [&path, &other].map(|file| std::fs::read_to_string(file).unwrap());
            assert_eq!(now, ["other", ""], "they have changed places");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
