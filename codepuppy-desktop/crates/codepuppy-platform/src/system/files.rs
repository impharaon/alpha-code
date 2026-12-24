//! Files and folders in the hands of the system: opened with another application, shown in their folder,
//! copied to where the user wants them. What the user chooses in a dialog, shares or copies as a picture
//! belongs to a window and is in `codepuppy_ui::system`.
//!
//! Whether a file may be opened at all is decided before: this hands on whatever path it is given.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf, absolute};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use super::SystemFailure;
use crate::subprocess::{RunError, ToolRun, run, windows_system_tool};
use crate::{HostTarget, host_target};

/// The system is asked to open it and answers; it does not wait for the application.
const ANSWERS_WITHIN: Duration = Duration::from_secs(15);

/// Files and folders in the hands of the system. Used on a lane.
pub trait SystemFilesPort: Send + Sync {
    /// Opens `path` with the application of the identifier `with`, or with the one the system has for it.
    /// `Gone`: the file or that application is not there. `Unsupported`: no application opens such a file.
    fn open(&self, path: &Path, with: Option<&str>) -> Result<(), SystemFailure>;
    /// Shows what `path` holds in the quick look of the system, in the place of the file before it.
    fn look(&self, path: &Path) -> Result<(), SystemFailure>;
    /// Shows `path` selected in its folder.
    fn reveal(&self, path: &Path) -> Result<(), SystemFailure>;
    /// Copies the file `from` to `to`, in the place of what is there: the dialog of the system has asked.
    fn save_copy(&self, from: &Path, to: &Path) -> Result<(), SystemFailure>;
}

/// The file manager and the applications of this system. The Windows side has not run yet.
#[derive(Debug)]
pub struct SystemFiles {
    /// `None`: this system has none.
    opener: Option<PathBuf>,
    /// The quick look of macOS.
    looker: Option<PathBuf>,
    /// The quick look that is open.
    shown: Mutex<Option<Child>>,
}

impl Default for SystemFiles {
    fn default() -> Self {
        let opener = match host_target() {
            HostTarget::MacOs => Some(PathBuf::from("/usr/bin/open")),
            HostTarget::Windows => Some(windows_system_tool("..\\explorer.exe")),
            HostTarget::Linux | HostTarget::Other => None,
        };
        let looker = (host_target() == HostTarget::MacOs).then(|| PathBuf::from("/usr/bin/qlmanage"));
        Self { opener, looker, shown: Mutex::default() }
    }
}

impl SystemFiles {
    /// Whether the system took `path`, which is there, with `option` before it.
    fn hand_over(&self, path: &Path, option: &[&str]) -> Result<bool, SystemFailure> {
        fs::symlink_metadata(path)?;
        let opener = self.opener.as_deref().ok_or(SystemFailure::Unsupported)?;
        // One that begins with a line would be read as an option.
        let path = absolute(path)?.into_os_string();
        let mut args: Vec<OsString> = option.iter().map(OsString::from).collect();
        match args.last_mut() {
            // Windows wants it in one word.
            Some(select) if host_target() == HostTarget::Windows => select.push(path),
            _ => args.push(path),
        }
        match run(ToolRun { program: opener, args, stdin: Vec::new(), timeout: ANSWERS_WITHIN, stdout_cap: 0 }) {
            // `explorer` ends with 1 when it did.
            Ok(said) => Ok(said.status.success() || host_target() == HostTarget::Windows),
            Err(RunError::Spawn(kind)) => Err(io::Error::from(kind).into()),
            Err(RunError::TimedOut | RunError::Wait(_)) => Err(SystemFailure::Unknown),
        }
    }
}

impl Drop for SystemFiles {
    /// It closes with the application.
    fn drop(&mut self) {
        end_look(&mut self.shown.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

/// Closes the quick look that is open, unless the user did.
fn end_look(look: &mut Option<Child>) {
    if let Some(mut open) = look.take() {
        open.kill().ok();
        open.wait().ok();
    }
}

impl SystemFilesPort for SystemFiles {
    fn open(&self, path: &Path, with: Option<&str>) -> Result<(), SystemFailure> {
        let taken = match with {
            None => self.hand_over(path, &[])?,
            // No other system names an application by an identifier.
            Some(_) if host_target() != HostTarget::MacOs => return Err(SystemFailure::Unsupported),
            Some(application) if self.hand_over(path, &["-b", application])? => true,
            Some(_) => return Err(SystemFailure::Gone),
        };
        if taken { Ok(()) } else { Err(SystemFailure::Unsupported) }
    }

    fn look(&self, path: &Path) -> Result<(), SystemFailure> {
        fs::symlink_metadata(path)?;
        let looker = self.looker.as_deref().ok_or(SystemFailure::Unsupported)?;
        let mut look = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        end_look(&mut look);
        // It runs until the user closes it.
        let mut show = Command::new(looker);
        show.arg("-p").arg(absolute(path)?);
        *look = Some(show.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        Ok(())
    }

    fn reveal(&self, path: &Path) -> Result<(), SystemFailure> {
        let option = if host_target() == HostTarget::Windows { "/select," } else { "-R" };
        if self.hand_over(path, &[option])? { Ok(()) } else { Err(SystemFailure::Unknown) }
    }

    fn save_copy(&self, from: &Path, to: &Path) -> Result<(), SystemFailure> {
        Ok(copy_to(from, to)?)
    }
}

/// Makes the folder at `path`, with those above it. One that is there stays as it is; anything else in its
/// place is refused.
pub fn make_folder(path: &Path) -> Result<(), SystemFailure> {
    Ok(fs::create_dir_all(path)?)
}

/// Written straight to `to`: beside it the system may let us write nothing, because the user chose this one
/// place. What was begun there and could not be finished is taken away again.
pub(super) fn copy_to(from: &Path, to: &Path) -> io::Result<()> {
    let source = fs::canonicalize(from)?;
    let there = fs::canonicalize(to).ok();
    if there.as_ref() == Some(&source) {
        return Ok(());
    }
    let copied = fs::copy(&source, to).map(drop);
    if copied.is_err() && there.is_none() {
        fs::remove_file(to).ok();
    }
    copied
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("codepuppy-files-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn a_copy_takes_the_place_the_user_chose_and_says_why_it_cannot() {
        let folder = folder("copy");
        let files = SystemFiles::default();
        let (from, to) = (folder.join("报告.md"), folder.join("copy.md"));
        fs::write(&from, "new").unwrap();
        fs::write(&to, "older and longer").unwrap();
        files.save_copy(&from, &to).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "new");
        files.save_copy(&from, &from).unwrap();
        assert_eq!(fs::read_to_string(&from).unwrap(), "new", "a file saved over itself is still there");
        assert_eq!(files.save_copy(&folder.join("missing"), &to), Err(SystemFailure::Gone));
        assert_eq!(files.save_copy(&from, &folder.join("missing/copy.md")), Err(SystemFailure::Gone));
        assert_eq!(fs::read_to_string(&to).unwrap(), "new", "a copy that fails leaves what there was");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let closed = folder.join("closed");
            fs::create_dir(&closed).unwrap();
            fs::set_permissions(&closed, fs::Permissions::from_mode(0o500)).unwrap();
            assert_eq!(files.save_copy(&from, &closed.join("copy.md")), Err(SystemFailure::NotPermitted));
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_folder_is_made_once_and_never_in_the_place_of_a_file() {
        let folder = folder("made");
        let made = folder.join("home/code-puppy");
        make_folder(&made).unwrap();
        fs::write(made.join("kept"), "x").unwrap();
        make_folder(&made).unwrap();
        assert_eq!(fs::read_to_string(made.join("kept")).unwrap(), "x");
        assert!(make_folder(&made.join("kept")).is_err());
        assert_eq!(fs::read_to_string(made.join("kept")).unwrap(), "x");
        fs::remove_dir_all(&folder).unwrap();
    }

    /// `native_system` lets an application of its own open a file; what the file manager shows would come
    /// before the windows of whoever sits here.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_system_says_what_is_missing() {
        use std::os::unix::fs::PermissionsExt;
        let folder = folder("open");
        let files = SystemFiles::default();
        let file = folder.join("a.codepuppy-opened-by-nothing");
        fs::write(&file, "x").unwrap();
        assert_eq!(files.open(&file, None), Err(SystemFailure::Unsupported), "no application opens it");
        assert_eq!(files.open(&file, Some("com.tide.codepuppy.adapter-check.none")), Err(SystemFailure::Gone));
        assert_eq!(files.open(&folder.join("missing"), None), Err(SystemFailure::Gone));
        assert_eq!(files.reveal(&folder.join("missing")), Err(SystemFailure::Gone));
        assert_eq!(files.look(&folder.join("missing")), Err(SystemFailure::Gone));
        let none = SystemFiles { opener: None, looker: None, shown: Mutex::default() };
        assert_eq!(none.reveal(&file), Err(SystemFailure::Unsupported));
        assert_eq!(none.look(&file), Err(SystemFailure::Unsupported));

        let said = folder.join("said");
        let opener = folder.join("open");
        fs::write(&opener, format!("#!/bin/sh\nprintf '%s ' \"$@\" > '{}'\n", said.display())).unwrap();
        fs::set_permissions(&opener, fs::Permissions::from_mode(0o700)).unwrap();
        SystemFiles { opener: Some(opener), looker: None, shown: Mutex::default() }.reveal(&file).unwrap();
        assert_eq!(fs::read_to_string(&said).unwrap(), format!("-R {} ", file.display()));

        // One quick look at a time, which ends with the application if the user does not end it.
        let looker = folder.join("look");
        fs::write(&looker, "#!/bin/sh\nprintf '%s ' \"$@\" > \"$2.seen\"\nexec /bin/sleep 60\n").unwrap();
        fs::set_permissions(&looker, fs::Permissions::from_mode(0o700)).unwrap();
        let files = SystemFiles { opener: None, looker: Some(looker), shown: Mutex::default() };
        let open = || files.shown.lock().unwrap().as_ref().map(Child::id).unwrap();
        let runs = |id: u32| Command::new("/bin/ps").args(["-p", &id.to_string()]).output().unwrap().status.success();
        files.look(&file).unwrap();
        let (first, seen) = (open(), folder.join("a.codepuppy-opened-by-nothing.seen"));
        while fs::read_to_string(&seen).unwrap_or_default().is_empty() {
            assert!(runs(first));
        }
        assert_eq!(fs::read_to_string(&seen).unwrap(), format!("-p {} ", file.display()));
        files.look(&file).unwrap();
        let second = open();
        assert!(!runs(first) && runs(second));
        drop(files);
        assert!(!runs(second));
        fs::remove_dir_all(&folder).unwrap();
    }
}
