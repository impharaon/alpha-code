//! Files and folders in the hands of the system: opened with another application, shown in their folder,
//! copied to where the user wants them. What the user chooses in a dialog, shares or copies as a picture
//! belongs to a window and is in `codepuppy_ui::system`.
//!
//! A file of a workspace goes through the guard of the released client: anybody may have written it.

use std::cell::Cell;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf, absolute};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_workspace::{CommitOutcome, ExpectedTarget, FileFailure, FileReplacePort};

use super::SystemFailure;
use super::editors::{InstalledEditor, installed};
use super::new_file::{commit_save, io_file_failure, put_in_place, put_where_free};
use crate::fs_identity::{canonical_path, file_revision, identity_of};
use crate::process::start;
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
    /// What was there. The dialog of the system has asked whether it may be replaced.
    was_there: Option<Found>,
}

/// What stands at a path, with every link followed. A link that leads nowhere stands there itself.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Found {
    real: PathBuf,
    identity: Option<(u64, u64)>,
}

impl Found {
    fn at(path: &Path) -> Option<Found> {
        let own = fs::symlink_metadata(path).ok()?;
        let led = fs::canonicalize(path).and_then(|real| Ok((fs::metadata(&real)?, real)));
        let (about, real) = led.unwrap_or_else(|_| (own, path.to_path_buf()));
        Some(Found { identity: identity_of(&real, &about).ok(), real })
    }
}

impl CopyPlace {
    /// The user has chosen `path` just now.
    pub fn chosen_now(path: PathBuf) -> CopyPlace {
        CopyPlace { was_there: Found::at(&path), path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether something is replaced there now, which is what the user was asked about. `Taken`: something else is
    /// there by now, or the way there leads elsewhere.
    fn replaces(&self) -> Result<bool, SystemFailure> {
        match Found::at(&self.path) {
            None => Ok(false),
            now if now == self.was_there => Ok(true),
            Some(_) => Err(SystemFailure::Taken),
        }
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
pub struct SystemFiles {
    opener: Option<PathBuf>,
    looker: Option<PathBuf>,
    shown: Mutex<Option<Child>>,
    store: Option<Arc<dyn FileReplacePort>>,
}

impl Default for SystemFiles {
    fn default() -> Self {
        Self::make(None)
    }
}

impl SystemFiles {
    pub fn with_store(store: Arc<dyn FileReplacePort>) -> Self {
        Self::make(Some(store))
    }

    fn make(store: Option<Arc<dyn FileReplacePort>>) -> Self {
        let opener = match host_target() {
            HostTarget::MacOs => Some(PathBuf::from("/usr/bin/open")),
            HostTarget::Windows => Some(windows_system_tool("..\\explorer.exe")),
            HostTarget::Linux | HostTarget::Other => None,
        };
        let looker = (host_target() == HostTarget::MacOs).then(|| PathBuf::from("/usr/bin/qlmanage"));
        Self { opener, looker, shown: Mutex::default(), store }
    }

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
        *look = Some(start(
            Command::new(looker)
                .arg("-p")
                .arg(absolute(path)?)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )?);
        Ok(())
    }

    fn reveal(&self, handed: Handed<'_>) -> Result<(), SystemFailure> {
        let option = if host_target() == HostTarget::Windows { "/select," } else { "-R" };
        if self.hand_over(&handed.path()?, &[option])? { Ok(()) } else { Err(SystemFailure::Unknown) }
    }

    fn save_copy(&self, from: Handed<'_>, to: &CopyPlace) -> Result<(), SystemFailure> {
        copy_to(&from.path()?, to, self.store.as_deref())
    }

    fn editors(&self) -> Vec<InstalledEditor> {
        installed()
    }
}

/// Writes `text` to `to` under the same terms as [`SystemFilesPort::save_copy`]. Used on a lane.
pub fn save_text(text: &str, to: &CopyPlace) -> Result<(), SystemFailure> {
    save_bytes_with(text.as_bytes(), to, None)
}

pub fn save_bytes_with(bytes: &[u8], to: &CopyPlace, store: Option<&dyn FileReplacePort>) -> Result<(), SystemFailure> {
    write_place(to, store, |path, file| match file {
        Some(mut f) => f.set_len(0).and_then(|()| f.write_all(bytes)),
        None => fs::write(path, bytes),
    })
}

/// Has `write` write the file itself, under the same terms: it gets one that is still empty. What it says against it is
/// said as it is.
pub fn save_by<E: From<SystemFailure>>(
    to: &CopyPlace,
    store: Option<&dyn FileReplacePort>,
    write: impl Fn(&Path) -> Result<(), E>,
) -> Result<(), E> {
    let said = Cell::new(None);
    let written = write_place(to, store, |path, _| {
        write(path).map_err(|why| {
            said.set(Some(why));
            io::Error::from(ErrorKind::Other)
        })
    });
    written.map_err(|failure| said.take().unwrap_or_else(|| E::from(failure)))
}

/// Makes the folder at `path`, with those above it. One that is there stays as it is; anything else in its
/// place is refused.
pub fn make_folder(path: &Path) -> Result<(), SystemFailure> {
    Ok(fs::create_dir_all(path)?)
}

pub(super) fn copy_to(from: &Path, to: &CopyPlace, store: Option<&dyn FileReplacePort>) -> Result<(), SystemFailure> {
    let source = fs::canonicalize(from)?;
    if to.was_there.as_ref().is_some_and(|there| there.real == source) {
        return Ok(());
    }
    write_place(to, store, |path, file| {
        let mut src = File::open(&source)?;
        if !src.metadata()?.is_file() {
            return Err(io::Error::from(ErrorKind::InvalidInput));
        }
        let mut dst = file.map_or_else(|| OpenOptions::new().write(true).truncate(true).open(path), Ok)?;
        dst.set_len(0).and_then(|()| io::copy(&mut src, &mut dst).map(drop))
    })
}

fn write_place(
    to: &CopyPlace,
    store: Option<&dyn FileReplacePort>,
    write: impl Fn(&Path, Option<File>) -> io::Result<()>,
) -> Result<(), SystemFailure> {
    // Looked at before it is said whose file it is: another one that comes now does not count for the one that was
    // there. What cannot be read, as a link that leads nowhere, has none.
    let content = |there: &Found| file_revision(&there.real, u64::MAX).ok().map(RevisionToken::from_digest);
    let was = to.was_there.as_ref().and_then(content);
    let replaces = to.replaces()?;
    let there = to.was_there.as_ref().filter(|_| replaces);
    let expected = match there {
        None => Some(ExpectedTarget::Absent),
        Some(_) => was.clone().map(|was| ExpectedTarget::present_digest(was, None)),
    };
    if let (Some(store), Some(expected)) = (store, expected) {
        let place = there.map_or(&to.path, |there| &there.real);
        match commit_to(store, place, expected, &write) {
            // The user chose this one place, and beside it the system may let us write nothing.
            Err(SystemFailure::NotPermitted) if there.is_some() => {}
            done => return done,
        }
    }
    let Some(there) = there else { return Ok(put_where_free(&to.path, |p, f| write(p, Some(f)))?) };
    // To write it may take a while.
    let is_still_there = || {
        let is_as_it_was = to.replaces().is_ok() && content(there) == was;
        is_as_it_was.then_some(()).ok_or(io::Error::from(ErrorKind::AlreadyExists))
    };
    match put_in_place(&there.real, |p, f| write(p, Some(f)).and_then(|()| is_still_there())) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            // One after the other: nothing but this tells what another one writes into the same file.
            static STRAIGHT: Mutex<()> = Mutex::new(());
            let _alone = STRAIGHT.lock().unwrap_or_else(PoisonError::into_inner);
            Ok(put_straight_to(&there.real, true, |p, f| is_still_there().and_then(|()| write(p, Some(f))))?)
        }
        written => Ok(written?),
    }
}

/// Has the one executor of file commits put what `write` writes to `place`, where it finds what is `expected`: it
/// compares what it really took the place of, and gives anything else back.
fn commit_to(
    store: &dyn FileReplacePort,
    place: &Path,
    expected: ExpectedTarget,
    write: &impl Fn(&Path, Option<File>) -> io::Result<()>,
) -> Result<(), SystemFailure> {
    let parent = canonical_path(place.parent().ok_or(SystemFailure::Gone)?)?;
    let name = place.file_name().and_then(|n| n.to_str()).ok_or(SystemFailure::NotPermitted)?;
    let root = CanonicalDirectory::new(parent.to_str().ok_or(SystemFailure::Unknown)?.replace('\\', "/"))
        .map_err(|_| SystemFailure::NotPermitted)?;
    let mut refused = None;
    let mut fill = |staged: &Path| {
        write(staged, None).map_err(|error| {
            refused = Some(SystemFailure::from(&error));
            io_file_failure(&error)
        })
    };
    match commit_save(store, &root, name, expected, &mut fill) {
        CommitOutcome::Saved { .. } => Ok(()),
        CommitOutcome::Changed { .. } => Err(SystemFailure::Taken),
        CommitOutcome::Failed(FileFailure::NoPermission) => Err(SystemFailure::NotPermitted),
        CommitOutcome::Failed(FileFailure::Missing) => Err(SystemFailure::Gone),
        CommitOutcome::Failed(_) | CommitOutcome::Unknown(_) => Err(refused.unwrap_or(SystemFailure::Unknown)),
    }
}

/// `write` gets what is there as it is. What was begun in an empty place and could not be finished is taken away
/// again only when the path still points to the exact object this call created.
fn put_straight_to(to: &Path, replaces: bool, write: impl Fn(&Path, File) -> io::Result<()>) -> io::Result<()> {
    let (file, is_new) = match OpenOptions::new().write(true).create_new(true).open(to) {
        Err(error) if replaces && error.kind() == io::ErrorKind::AlreadyExists => {
            (OpenOptions::new().write(true).open(to)?, false)
        }
        opened => (opened?, true),
    };
    let id = |m: fs::Metadata| identity_of(to, &m).ok();
    let created_id = is_new.then(|| file.metadata().ok().and_then(id)).flatten();
    let written = write(to, file);
    if written.is_err() && created_id.is_some() && fs::symlink_metadata(to).ok().and_then(id) == created_id {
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

    /// The user said that this one file may be replaced. What came into its place since, or where the way there leads
    /// by now, they were not asked about.
    #[cfg(unix)]
    #[test]
    fn an_export_replaces_only_the_file_that_was_there_when_the_user_chose_it() {
        use std::os::unix::fs::symlink;
        let folder = fs::canonicalize(folder("swapped")).unwrap();
        let (project, elsewhere) = (folder.join("project"), folder.join("home"));
        let (bills, notes, from) = (project.join("bills.csv"), elsewhere.join("bills.csv"), folder.join("from.csv"));
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(&notes, "what the user wrote").unwrap();
        fs::write(&from, "new").unwrap();
        let swap = |swapped: &str| match swapped {
            "a link" => {
                fs::remove_file(&bills).unwrap();
                symlink(&notes, &bills).unwrap();
            }
            "a folder that is a link" => {
                fs::remove_dir_all(&project).unwrap();
                symlink(&elsewhere, &project).unwrap();
            }
            _ => {
                fs::write(project.join("other"), "what the user wrote").unwrap();
                fs::rename(project.join("other"), &bills).unwrap();
            }
        };
        let export = |way: &str, to: &CopyPlace| match way {
            "words" => save_text("new", to),
            _ => SystemFiles::default().save_copy(Handed::Own(&from), to),
        };
        for swapped in ["a link", "a folder that is a link", "another file"] {
            for way in ["words", "a copy"] {
                fs::remove_file(&project).or_else(|_| fs::remove_dir_all(&project)).ok();
                fs::create_dir_all(&project).unwrap();
                fs::write(&bills, "older").unwrap();
                let place = now(&bills);
                swap(swapped);
                let done = export(way, &place);
                let kept = [&notes, &bills].map(|path| fs::read_to_string(path).unwrap());
                assert_eq!(
                    (done, kept),
                    (Err(SystemFailure::Taken), ["what the user wrote"; 2].map(String::from)),
                    "{way}, {swapped}"
                );
                assert!(fs::read_dir(&project).unwrap().count() == 1, "nothing it began is left: {way}, {swapped}");
            }
        }
        // It was taken away since: nothing is replaced, and the place is the one the user chose.
        fs::remove_file(&bills).unwrap();
        fs::write(&bills, "older").unwrap();
        let place = now(&bills);
        fs::remove_file(&bills).unwrap();
        assert_eq!((save_text("new", &place), fs::read_to_string(&bills).unwrap()), (Ok(()), String::from("new")));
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

    /// Finding #1: if direct exclusive creation (`create_new`) opened `to`, another writer renamed a
    /// user file onto `to` meanwhile, and the write subsequently failed, cleanup must verify object
    /// identity and never unlink the user's file at `to`.
    #[cfg(unix)]
    #[test]
    fn failed_direct_write_never_deletes_user_file_placed_at_target_meanwhile() {
        let folder = folder("direct-race");
        let slow = folder.join("slow.fifo");
        assert!(std::process::Command::new("/usr/bin/mkfifo").arg(&slow).status().unwrap().success());
        let user_tmp = folder.join("user.tmp");
        let to = folder.join("target.md");
        fs::write(&user_tmp, "user kept").unwrap();

        std::thread::scope(|scope| {
            let writer = scope.spawn(|| put_straight_to(&to, false, |path, _| fs::copy(&slow, path).map(drop)));
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while !to.exists() {
                assert!(std::time::Instant::now() < deadline, "put_straight_to never created target");
                std::thread::sleep(Duration::from_millis(2));
            }
            fs::rename(&user_tmp, &to).unwrap();
            drop(OpenOptions::new().write(true).open(&slow).unwrap());
            assert!(writer.join().unwrap().is_err());
        });

        assert_eq!(
            fs::read_to_string(&to).ok().as_deref(),
            Some("user kept"),
            "failed write cleanup must never delete a user file placed at target meanwhile"
        );
        fs::remove_dir_all(&folder).unwrap();
    }

    /// Findings #11 & #1 (Cause 1, I-45): saving a new copy through `FileReplacePort::commit_file`
    /// on a filesystem without hard links uses 1x payload space (renaming staged over a 0-byte
    /// placeholder rather than copying a second full file) and never deletes a user file placed at
    /// the target path meanwhile.
    #[test]
    fn non_hardlink_store_commit_uses_single_copy_space_and_preserves_user_file_on_conflict() {
        use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
        use codepuppy_workspace::{
            COMMIT_STAGE_PREFIX, CommitOps, CommitSlot, CommitSource, ExchangeResult, FileCommitRequest,
            FolderFilesPort, HardLinkResult, MoveAsideResult, PlaceholderResult, TargetState, commit_target,
        };

        struct NonHardlinkCommitStore {
            peak_dest_bytes: std::sync::atomic::AtomicU64,
        }
        impl FileReplacePort for NonHardlinkCommitStore {
            fn replace(
                &self,
                _: &CanonicalDirectory,
                _: &str,
                _: Option<&[u8]>,
                _: &[u8],
            ) -> Result<(), MutationFailure<FileFailure>> {
                Ok(())
            }
            fn commit_file(&self, req: &mut FileCommitRequest<'_>, files: &dyn FolderFilesPort) -> CommitOutcome {
                let root = Path::new(req.root.as_str());
                let target = root.join(req.place);
                let staged = root.join(format!("{COMMIT_STAGE_PREFIX}1"));
                let _ = fs::remove_file(&staged);
                let desired = match &mut req.source {
                    CommitSource::Bytes { bytes, .. } => {
                        let slice: &[u8] = bytes;
                        fs::write(&staged, slice).unwrap();
                        RevisionToken::of_bytes(slice)
                    }
                    CommitSource::WriteToPath(writer) => {
                        File::create(&staged).unwrap();
                        if let Err(err) = writer(&staged) {
                            let _ = fs::remove_file(&staged);
                            return CommitOutcome::Failed(err);
                        }
                        RevisionToken::of_bytes(&fs::read(&staged).unwrap())
                    }
                };
                let measure = || {
                    let total: u64 = fs::read_dir(root)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter_map(|e| e.metadata().ok().map(|m| m.len()))
                        .sum();
                    self.peak_dest_bytes.fetch_max(total, std::sync::atomic::Ordering::SeqCst);
                };
                measure();
                struct Ops<'a> {
                    target: &'a Path,
                    staged: &'a Path,
                    files: &'a dyn FolderFilesPort,
                    measure: &'a dyn Fn(),
                }
                impl CommitOps for Ops<'_> {
                    fn inspect(&self, slot: CommitSlot, _: bool) -> Result<TargetState, FileFailure> {
                        let p = match slot {
                            CommitSlot::Target => self.target,
                            _ => self.staged,
                        };
                        match fs::symlink_metadata(p) {
                            Err(e) if e.kind() == ErrorKind::NotFound => Ok(TargetState::Absent),
                            Err(e) => Err(io_file_failure(&e)),
                            Ok(m) if m.is_file() => {
                                let bytes = fs::read(p).map_err(|e| io_file_failure(&e))?;
                                Ok(TargetState::regular(
                                    self.files.object_facts(p).and_then(|f| f.identity),
                                    m.len(),
                                    RevisionToken::of_bytes(&bytes),
                                ))
                            }
                            Ok(_) => Err(FileFailure::NotAFile),
                        }
                    }
                    fn exchange(&self) -> ExchangeResult {
                        ExchangeResult::Unsupported
                    }
                    fn move_target_to_aside(&self) -> MoveAsideResult {
                        MoveAsideResult::TargetMissing
                    }
                    fn hard_link_staged(&self) -> HardLinkResult {
                        (self.measure)();
                        HardLinkResult::Unsupported
                    }
                    fn create_empty_placeholder(&self) -> PlaceholderResult {
                        let res = match OpenOptions::new().write(true).create_new(true).open(self.target) {
                            Ok(_) => PlaceholderResult::Created(
                                self.files.object_facts(self.target).and_then(|f| f.identity),
                            ),
                            Err(e) if e.kind() == ErrorKind::AlreadyExists => PlaceholderResult::AlreadyExists,
                            Err(e) => PlaceholderResult::Failed(io_file_failure(&e)),
                        };
                        (self.measure)();
                        res
                    }
                    fn rename_to_target(&self, _: CommitSlot) -> Result<(), FileFailure> {
                        let r = fs::rename(self.staged, self.target).map_err(|e| io_file_failure(&e));
                        (self.measure)();
                        r
                    }
                    fn remove(&self, slot: CommitSlot) {
                        let p = match slot {
                            CommitSlot::Target => self.target,
                            _ => self.staged,
                        };
                        let _ = fs::remove_file(p);
                    }
                    fn sync_directory(&self) -> Result<(), FileFailure> {
                        Ok(())
                    }
                }
                let id = files.object_facts(&staged).and_then(|f| f.identity);
                commit_target(
                    &Ops { target: &target, staged: &staged, files, measure: &measure },
                    &req.expected,
                    &desired,
                    id,
                )
            }
        }

        let src_dir = folder("non-hl-src");
        let dst_dir = folder("non-hl-dst");
        let payload = vec![b'x'; 65_536];
        let from = src_dir.join("big.bin");
        fs::write(&from, &payload).unwrap();

        let store = Arc::new(NonHardlinkCommitStore { peak_dest_bytes: std::sync::atomic::AtomicU64::new(0) });
        let files = SystemFiles::with_store(Arc::clone(&store) as Arc<dyn FileReplacePort>);
        let to = dst_dir.join("saved.bin");
        let place = now(&to);
        files.save_copy(Handed::Own(&from), &place).unwrap();
        assert_eq!(fs::read(&to).unwrap(), payload);
        assert_eq!(
            store.peak_dest_bytes.load(std::sync::atomic::Ordering::SeqCst),
            payload.len() as u64,
            "destination folder on non-hardlink volume must use 1x payload space, never 2x"
        );

        // User places a file at free target after dialog selection -> Taken, user's file untouched.
        let taken_path = dst_dir.join("user.bin");
        let taken_place = now(&taken_path);
        fs::write(&taken_path, b"user file").unwrap();
        assert_eq!(files.save_copy(Handed::Own(&from), &taken_place), Err(SystemFailure::Taken));
        assert_eq!(fs::read(&taken_path).unwrap(), b"user file");

        fs::remove_dir_all(&src_dir).unwrap();
        fs::remove_dir_all(&dst_dir).unwrap();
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
        let none = SystemFiles { opener: None, looker: None, shown: Mutex::default(), store: None };
        assert_eq!(none.reveal(Handed::Own(&file)), Err(SystemFailure::Unsupported));
        assert_eq!(none.look(Handed::Own(&file)), Err(SystemFailure::Unsupported));

        let said = folder.join("said");
        let opener = folder.join("open");
        fs::write(&opener, format!("#!/bin/sh\nprintf '%s ' \"$@\" > '{}'\n", said.display())).unwrap();
        fs::set_permissions(&opener, fs::Permissions::from_mode(0o700)).unwrap();
        let files = SystemFiles { opener: Some(opener), looker: None, shown: Mutex::default(), store: None };
        files.reveal(Handed::Own(&file)).unwrap();
        assert_eq!(fs::read_to_string(&said).unwrap(), format!("-R {} ", file.display()));

        // One quick look at a time, which ends with the application if the user does not end it.
        let looker = folder.join("look");
        fs::write(&looker, "#!/bin/sh\nprintf '%s ' \"$@\" > \"$2.seen\"\nexec /bin/sleep 60\n").unwrap();
        fs::set_permissions(&looker, fs::Permissions::from_mode(0o700)).unwrap();
        let files = SystemFiles { opener: None, looker: Some(looker), shown: Mutex::default(), store: None };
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
        let files = SystemFiles { opener: Some(opener), looker: None, shown: Mutex::default(), store: None };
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
