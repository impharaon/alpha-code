//! Files and folders in the hands of the system: opened with another application, shown in their folder,
//! copied to where the user wants them. What the user chooses in a dialog, shares or copies as a picture
//! belongs to a window and is in `codepuppy_ui::system`.
//!
//! A file of a workspace goes through the guard of the released client: anybody may have written it.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf, absolute};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use super::SystemFailure;
use super::editors::{InstalledEditor, installed};
use super::new_file::{put_in_place, put_where_free};
use crate::subprocess::{RunError, ToolRun, run, windows_system_tool};
use crate::{HostTarget, host_target};

/// The system is asked to open it and answers; it does not wait for the application.
const ANSWERS_WITHIN: Duration = Duration::from_secs(15);

/// What the system is handed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handed<'a> {
    /// The file at `file` below the folder `workspace`, as the released client hands one on
    /// (`packages/ext/host/shared/workspace-file.ts`): no link, no folder, so no application either, and
    /// nothing outside the workspace. What the system does with the file is not asked, as there.
    OfWorkspace { workspace: &'a Path, file: &'a str },
    /// A file or a folder of the application itself, or one the user chose.
    Own(&'a Path),
}

/// Where the user wants a file, as it was there when they chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyPlace {
    path: PathBuf,
    /// Something was there, and the dialog of the system has asked whether it may be replaced.
    was_taken: bool,
}

impl CopyPlace {
    /// The user has chosen `path` just now.
    pub fn chosen_now(path: PathBuf) -> CopyPlace {
        let was_taken = fs::symlink_metadata(&path).is_ok();
        CopyPlace { path, was_taken }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether what is there may be replaced.
    pub const fn was_taken(&self) -> bool {
        self.was_taken
    }
}

/// Files and folders in the hands of the system. Used on a lane. `NotPermitted`: a workspace has no such
/// file to hand on, only something else in its place.
pub trait SystemFilesPort: Send + Sync {
    /// Opens `handed` with the application of the identifier `with`, or with the one the system has for it.
    /// `Gone`: the file or that application is not there. `Unsupported`: no application opens such a file.
    fn open(&self, handed: Handed<'_>, with: Option<&str>) -> Result<(), SystemFailure>;
    /// Shows what `handed` holds in the quick look of the system, in the place of the file before it.
    fn look(&self, handed: Handed<'_>) -> Result<(), SystemFailure>;
    /// Shows `handed` selected in its folder.
    fn reveal(&self, handed: Handed<'_>) -> Result<(), SystemFailure>;
    /// Copies the file `from` to `to`, in the place of what was there. `Taken`: something came there since the
    /// user chose, and stays.
    fn save_copy(&self, from: Handed<'_>, to: &CopyPlace) -> Result<(), SystemFailure>;
    /// The editors [`Self::open`] can name, in the order they are offered in.
    fn editors(&self) -> Vec<InstalledEditor>;
}

impl Handed<'_> {
    fn path(self) -> Result<PathBuf, SystemFailure> {
        match self {
            Self::Own(path) => Ok(path.to_path_buf()),
            Self::OfWorkspace { workspace, file } => file_of(workspace, file),
        }
    }
}

/// Where `file` of `workspace` is, if it is a file itself and in there.
fn file_of(workspace: &Path, file: &str) -> Result<PathBuf, SystemFailure> {
    let has_drive = matches!(file.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    let is_below = !file.split('/').any(|part| matches!(part, "" | "." | ".."));
    if !workspace.is_absolute() || !is_below || has_drive || file.contains(['\0', '\\']) {
        return Err(SystemFailure::NotPermitted);
    }
    let path = workspace.join(file);
    // The file is no link, so only a folder above it could lead out.
    if fs::symlink_metadata(&path)?.is_file() && fs::canonicalize(&path)?.starts_with(fs::canonicalize(workspace)?) {
        Ok(path)
    } else {
        Err(SystemFailure::NotPermitted)
    }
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
    fn open(&self, handed: Handed<'_>, with: Option<&str>) -> Result<(), SystemFailure> {
        let path = &handed.path()?;
        let taken = match with {
            None => self.hand_over(path, &[])?,
            // No other system names an application by an identifier.
            Some(_) if host_target() != HostTarget::MacOs => return Err(SystemFailure::Unsupported),
            Some(application) if self.hand_over(path, &["-b", application])? => true,
            Some(_) => return Err(SystemFailure::Gone),
        };
        if taken { Ok(()) } else { Err(SystemFailure::Unsupported) }
    }

    fn look(&self, handed: Handed<'_>) -> Result<(), SystemFailure> {
        let path = handed.path()?;
        fs::symlink_metadata(&path)?;
        let looker = self.looker.as_deref().ok_or(SystemFailure::Unsupported)?;
        let mut look = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        end_look(&mut look);
        // It runs until the user closes it.
        let mut show = Command::new(looker);
        show.arg("-p").arg(absolute(path)?);
        *look = Some(show.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        Ok(())
    }

    fn reveal(&self, handed: Handed<'_>) -> Result<(), SystemFailure> {
        let option = if host_target() == HostTarget::Windows { "/select," } else { "-R" };
        if self.hand_over(&handed.path()?, &[option])? { Ok(()) } else { Err(SystemFailure::Unknown) }
    }

    fn save_copy(&self, from: Handed<'_>, to: &CopyPlace) -> Result<(), SystemFailure> {
        Ok(copy_to(&from.path()?, to)?)
    }

    fn editors(&self) -> Vec<InstalledEditor> {
        installed()
    }
}

/// Writes `text` to `to` under the same terms as [`SystemFilesPort::save_copy`]. Used on a lane.
pub fn save_text(text: &str, to: &CopyPlace) -> Result<(), SystemFailure> {
    save_bytes(text.as_bytes(), to)
}

/// Writes `bytes` to `to` under the same terms as [`SystemFilesPort::save_copy`]. Used on a lane.
pub fn save_bytes(bytes: &[u8], to: &CopyPlace) -> Result<(), SystemFailure> {
    Ok(put_at(to, |_, mut file| {
        file.set_len(0)?;
        file.write_all(bytes)
    })?)
}

/// Makes the folder at `path`, with those above it. One that is there stays as it is; anything else in its
/// place is refused.
pub fn make_folder(path: &Path) -> Result<(), SystemFailure> {
    Ok(fs::create_dir_all(path)?)
}

pub(super) fn copy_to(from: &Path, to: &CopyPlace) -> io::Result<()> {
    let source = fs::canonicalize(from)?;
    if to.was_taken && fs::canonicalize(&to.path).is_ok_and(|there| there == source) {
        return Ok(());
    }
    put_at(to, |path, _| fs::copy(&source, path).map(drop))
}

/// Has `write` fill the file at `to`: beside it first, so that what is there stays until the new one is whole.
/// A link in that place stays one: what it leads to is replaced.
fn put_at(to: &CopyPlace, write: impl Fn(&Path, File) -> io::Result<()>) -> io::Result<()> {
    let CopyPlace { path: to, was_taken } = to;
    if !was_taken {
        return match put_where_free(to, &write) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => put_straight_to(to, false, write),
            written => written,
        };
    }
    let there = fs::canonicalize(to).ok();
    let to = there.as_deref().unwrap_or(to);
    match put_in_place(to, &write) {
        // The user chose this one place, and beside it the system may let us write nothing.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => put_straight_to(to, true, write),
        written => written,
    }
}

/// `write` gets what is there as it is. What was begun in an empty place and could not be finished is taken away
/// again.
fn put_straight_to(to: &Path, replaces: bool, write: impl Fn(&Path, File) -> io::Result<()>) -> io::Result<()> {
    let (file, is_new) = match OpenOptions::new().write(true).create_new(true).open(to) {
        Err(error) if replaces && error.kind() == io::ErrorKind::AlreadyExists => {
            (OpenOptions::new().write(true).open(to)?, false)
        }
        opened => (opened?, true),
    };
    let written = write(to, file);
    if written.is_err() && is_new {
        fs::remove_file(to).ok();
    }
    written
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

    fn now(path: &Path) -> CopyPlace {
        CopyPlace::chosen_now(path.to_path_buf())
    }

    #[test]
    fn a_copy_takes_the_place_the_user_chose_and_says_why_it_cannot() {
        let folder = folder("copy");
        let files = SystemFiles::default();
        let (from, to) = (folder.join("报告.md"), folder.join("copy.md"));
        fs::write(&from, "new").unwrap();
        fs::write(&to, "older and longer").unwrap();
        files.save_copy(Handed::Own(&from), &now(&to)).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "new");
        files.save_copy(Handed::Own(&from), &now(&from)).unwrap();
        assert_eq!(fs::read_to_string(&from).unwrap(), "new", "a file saved over itself is still there");
        assert_eq!(files.save_copy(Handed::Own(&folder.join("missing")), &now(&to)), Err(SystemFailure::Gone));
        assert_eq!(
            files.save_copy(Handed::Own(&from), &now(&folder.join("missing/copy.md"))),
            Err(SystemFailure::Gone)
        );
        assert_eq!(fs::read_to_string(&to).unwrap(), "new", "a copy that fails leaves what there was");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let closed = folder.join("closed");
            fs::create_dir(&closed).unwrap();
            fs::set_permissions(&closed, fs::Permissions::from_mode(0o500)).unwrap();
            assert_eq!(
                files.save_copy(Handed::Own(&from), &now(&closed.join("copy.md"))),
                Err(SystemFailure::NotPermitted)
            );
            // A file of a folder that takes no other one, and a link to one that does.
            fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(closed.join("there.md"), "older").unwrap();
            fs::set_permissions(&closed, fs::Permissions::from_mode(0o500)).unwrap();
            files.save_copy(Handed::Own(&from), &now(&closed.join("there.md"))).unwrap();
            assert_eq!(fs::read_to_string(closed.join("there.md")).unwrap(), "new");
            fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
            let (link, linked) = (folder.join("link.md"), folder.join("linked.md"));
            fs::write(&linked, "older").unwrap();
            std::os::unix::fs::symlink(&linked, &link).unwrap();
            files.save_copy(Handed::Own(&from), &now(&link)).unwrap();
            assert!(link.is_symlink() && fs::read_to_string(&linked).unwrap() == "new");
        }
        // Something came to a free place after the user had chosen it.
        let free = now(&folder.join("free.md"));
        fs::write(folder.join("free.md"), "theirs").unwrap();
        assert_eq!(files.save_copy(Handed::Own(&from), &free), Err(SystemFailure::Taken));
        assert_eq!(fs::read_to_string(folder.join("free.md")).unwrap(), "theirs");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn words_are_written_where_the_user_chose_and_a_refusal_leaves_what_there_was() {
        let folder = folder("words");
        let to = folder.join("账单.csv");
        fs::write(&to, "older and longer").unwrap();
        save_text("时间,内容", &now(&to)).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "时间,内容");
        assert_eq!(save_text("new", &now(&folder.join("missing/words.csv"))), Err(SystemFailure::Gone));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&to, fs::Permissions::from_mode(0o400)).unwrap();
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
            let refused = save_text("newer", &now(&to));
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(refused, Err(SystemFailure::NotPermitted));
            // A file of a folder that takes no other one: nothing of the longer words is left after the new ones.
            fs::set_permissions(&to, fs::Permissions::from_mode(0o600)).unwrap();
            fs::write(&to, "older and longer").unwrap();
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
            let written = save_text("时间,内容", &now(&to));
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(written, Ok(()));
        }
        assert_eq!(fs::read_to_string(&to).unwrap(), "时间,内容");
        // Something came to a free place after the user had chosen it.
        let free = now(&folder.join("free.csv"));
        fs::write(folder.join("free.csv"), "theirs").unwrap();
        assert_eq!(save_text("ours", &free), Err(SystemFailure::Taken));
        assert_eq!(fs::read_to_string(folder.join("free.csv")).unwrap(), "theirs");
        fs::remove_dir_all(&folder).unwrap();
    }

    /// Two copies to one place that is still empty: the one that fails takes nothing away but what it began.
    #[cfg(unix)]
    #[test]
    fn a_copy_that_fails_leaves_what_another_one_wrote_meanwhile() {
        let folder = folder("two");
        let files = SystemFiles::default();
        // Opening it waits for somebody who writes, and it turns out to be no file to copy then.
        let slow = folder.join("slow");
        assert!(std::process::Command::new("/usr/bin/mkfifo").arg(&slow).status().unwrap().success());
        let (other, to) = (folder.join("other.md"), folder.join("copy.md"));
        fs::write(&other, "other").unwrap();
        std::thread::scope(|scope| {
            let first = scope.spawn(|| files.save_copy(Handed::Own(&slow), &now(&to)));
            // It says nowhere that it has begun.
            std::thread::sleep(Duration::from_millis(300));
            files.save_copy(Handed::Own(&other), &now(&to)).unwrap();
            drop(OpenOptions::new().write(true).open(&slow).unwrap());
            assert!(first.join().unwrap().is_err());
        });
        assert_eq!(fs::read_to_string(&to).unwrap(), "other");
        let left = fs::read_dir(&folder).unwrap().count();
        assert_eq!(left, 3, "nothing it began is left");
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
        assert_eq!(files.open(Handed::Own(&file), None), Err(SystemFailure::Unsupported), "no application opens it");
        assert_eq!(
            files.open(Handed::Own(&file), Some("com.tide.codepuppy.adapter-check.none")),
            Err(SystemFailure::Gone)
        );
        assert_eq!(files.open(Handed::Own(&folder.join("missing")), None), Err(SystemFailure::Gone));
        assert_eq!(files.reveal(Handed::Own(&folder.join("missing"))), Err(SystemFailure::Gone));
        assert_eq!(files.look(Handed::Own(&folder.join("missing"))), Err(SystemFailure::Gone));
        let none = SystemFiles { opener: None, looker: None, shown: Mutex::default() };
        assert_eq!(none.reveal(Handed::Own(&file)), Err(SystemFailure::Unsupported));
        assert_eq!(none.look(Handed::Own(&file)), Err(SystemFailure::Unsupported));

        let said = folder.join("said");
        let opener = folder.join("open");
        fs::write(&opener, format!("#!/bin/sh\nprintf '%s ' \"$@\" > '{}'\n", said.display())).unwrap();
        fs::set_permissions(&opener, fs::Permissions::from_mode(0o700)).unwrap();
        let files = SystemFiles { opener: Some(opener), looker: None, shown: Mutex::default() };
        files.reveal(Handed::Own(&file)).unwrap();
        assert_eq!(fs::read_to_string(&said).unwrap(), format!("-R {} ", file.display()));

        // One quick look at a time, which ends with the application if the user does not end it.
        let looker = folder.join("look");
        fs::write(&looker, "#!/bin/sh\nprintf '%s ' \"$@\" > \"$2.seen\"\nexec /bin/sleep 60\n").unwrap();
        fs::set_permissions(&looker, fs::Permissions::from_mode(0o700)).unwrap();
        let files = SystemFiles { opener: None, looker: Some(looker), shown: Mutex::default() };
        let open = || files.shown.lock().unwrap().as_ref().map(Child::id).unwrap();
        let runs = |id: u32| Command::new("/bin/ps").args(["-p", &id.to_string()]).output().unwrap().status.success();
        files.look(Handed::Own(&file)).unwrap();
        let (first, seen) = (open(), folder.join("a.codepuppy-opened-by-nothing.seen"));
        while fs::read_to_string(&seen).unwrap_or_default().is_empty() {
            assert!(runs(first));
        }
        assert_eq!(fs::read_to_string(&seen).unwrap(), format!("-p {} ", file.display()));
        files.look(Handed::Own(&file)).unwrap();
        let second = open();
        assert!(!runs(first) && runs(second));
        drop(files);
        assert!(!runs(second));
        fs::remove_dir_all(&folder).unwrap();
    }

    /// What anybody may have put in a workspace: the released client hands on its files, and nothing a file
    /// name could stand for.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_workspace_hands_on_its_files_and_nothing_else() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let folder = folder("guard");
        let (workspace, said) = (folder.join("workspace"), folder.join("said"));
        fs::create_dir_all(workspace.join("Evil.app/Contents")).unwrap();
        fs::create_dir_all(folder.join("outside")).unwrap();
        for file in ["workspace/notes/报告 1.md", "workspace/run.command", "outside/secret.md"] {
            fs::create_dir_all(folder.join(file).parent().unwrap()).unwrap();
            fs::write(folder.join(file), "x").unwrap();
        }
        fs::set_permissions(workspace.join("run.command"), fs::Permissions::from_mode(0o700)).unwrap();
        symlink("Evil.app", workspace.join("README.md")).unwrap();
        symlink("notes/报告 1.md", workspace.join("link.md")).unwrap();
        symlink(folder.join("outside"), workspace.join("out")).unwrap();
        symlink("notes", workspace.join("in")).unwrap();
        let opener = folder.join("open");
        fs::write(&opener, format!("#!/bin/sh\necho \"$*\" >> '{}'\n", said.display())).unwrap();
        fs::set_permissions(&opener, fs::Permissions::from_mode(0o700)).unwrap();
        let files = SystemFiles { opener: Some(opener), looker: None, shown: Mutex::default() };
        let to = folder.join("copy.md");
        let three = |file: &str| {
            let file = Handed::OfWorkspace { workspace: &workspace, file };
            [files.open(file, None), files.reveal(file), files.save_copy(file, &now(&to))]
        };
        // Without a quick look of its own this one says so of every file it would show.
        let look = |file: &str| files.look(Handed::OfWorkspace { workspace: &workspace, file });

        let absolute = folder.join("outside/secret.md");
        for refused in [
            "Evil.app",
            "README.md",
            "link.md",
            "notes",
            "out/secret.md",
            "../outside/secret.md",
            "notes/../run.command",
            "./run.command",
            "notes//报告 1.md",
            "notes\\报告 1.md",
            "C:run.command",
            absolute.to_str().unwrap(),
            "run.command\0",
            "",
        ] {
            assert_eq!(three(refused), [Err(SystemFailure::NotPermitted); 3], "{refused:?}");
            assert_eq!(look(refused), Err(SystemFailure::NotPermitted), "{refused:?}");
        }
        assert_eq!(three("missing.md"), [Err(SystemFailure::Gone); 3]);
        assert!(!said.exists() && !to.exists(), "nothing of that reached the system");

        let handed = ["notes/报告 1.md", "in/报告 1.md", "run.command"];
        for file in handed {
            assert_eq!(three(file), [Ok(()); 3], "{file}");
            assert_eq!(look(file), Err(SystemFailure::Unsupported), "{file}");
        }
        let said = fs::read_to_string(&said).unwrap();
        let expected: String = handed
            .map(|file| workspace.join(file))
            .iter()
            .map(|file| format!("{0}\n-R {0}\n", file.display()))
            .collect();
        assert_eq!(said, expected);
        assert_eq!(files.open(Handed::Own(&workspace), None), Ok(()), "a folder of the application is opened");
        fs::remove_dir_all(&folder).unwrap();
    }
}
