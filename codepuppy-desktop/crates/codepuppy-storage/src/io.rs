//! Side-effect-free reads and atomic durable writes (R4).

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};

/// Operating-system hardening the writer needs but may not implement itself: owner-only
/// permissions and directory durability live in `codepuppy-platform` (E5). The composition
/// root supplies an implementation.
pub trait WriteHardening: Send + Sync {
    /// Restricts a freshly created file to the current user before any confidential byte
    /// is written to it.
    fn restrict_to_owner(&self, path: &Path) -> io::Result<()>;
    /// Makes a completed rename in `directory` durable.
    fn sync_directory(&self, directory: &Path) -> io::Result<()>;
    /// Has the files `one` and `other` change places in one step. Not every system and file system can.
    fn exchange(&self, _one: &Path, _other: &Path) -> io::Result<()> {
        Err(io::Error::from(ErrorKind::Unsupported))
    }
}

/// Maximum number of exclusive temporary names tried before giving up.
const TEMP_ATTEMPTS: u32 = 64;

/// The kind of `error`, which decides what gets the user out of it.
pub fn classify(error: &io::Error) -> StorageFailure {
    match error.kind() {
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => StorageFailure::PermissionDenied,
        // A file where a folder belongs is there already when the folder is made.
        ErrorKind::IsADirectory | ErrorKind::NotADirectory | ErrorKind::AlreadyExists => StorageFailure::NotAFile,
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => StorageFailure::StorageFull,
        ErrorKind::Interrupted => StorageFailure::Interrupted,
        _ => StorageFailure::Other,
    }
}

/// Reads the exact bytes of `path`. Absence is `Missing`; nothing is renamed, created,
/// repaired or truncated, whatever the content.
pub fn read_raw(path: &Path) -> Result<RawReadOutcome, StorageFailure> {
    match fs::metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(RawReadOutcome::Missing),
        Err(error) => return Err(classify(&error)),
        Ok(metadata) if !metadata.is_file() => return Err(StorageFailure::NotAFile),
        Ok(_) => {}
    }
    let mut file = match File::open(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(RawReadOutcome::Missing),
        Err(error) => return Err(classify(&error)),
        Ok(file) => file,
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|error| classify(&error))?;
    Ok(RawReadOutcome::Bytes(bytes))
}

/// The names of all that is in `folder`; one that is not there has nothing in it. A list that broke off is none:
/// whoever went by it would take what it does not name for gone.
pub(crate) fn names_in(folder: &Path) -> Result<Vec<OsString>, StorageFailure> {
    let entries = match fs::read_dir(folder) {
        Err(_) if is_gone(folder) => return Ok(Vec::new()),
        entries => entries.map_err(|error| classify(&error))?.map(|entry| entry.map(|entry| entry.file_name())),
    };
    #[cfg(test)]
    let entries = crate::test_support::breaking_off(entries);
    entries.collect::<io::Result<_>>().map_err(|error| classify(&error))
}

/// One file by its name, with what it holds or why nobody can look into it.
pub type NamedRead = (String, Result<RawReadOutcome, StorageFailure>);

/// Reads every file that lies in `folder` itself. `None` when there is no such folder.
pub fn read_files(folder: &Path) -> Result<Option<Vec<NamedRead>>, StorageFailure> {
    let entries = match fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        entries => entries.map_err(|error| classify(&error))?,
    };
    let read = entries.map(|entry| {
        let entry = entry.map_err(|error| classify(&error))?;
        Ok((entry.file_name().to_string_lossy().into_owned(), read_raw(&entry.path())))
    });
    let is_file = |read: &Result<NamedRead, _>| !matches!(read, Ok((_, Err(StorageFailure::NotAFile))));
    read.filter(is_file).collect::<Result<_, _>>().map(Some)
}

/// Whether nothing is at `path` for certain. A look that is refused does not say that, nor does a link on the way that
/// leads nowhere for now, as to a disk that is not connected.
pub fn is_gone(path: &Path) -> bool {
    let is_there = |path: &Path| fs::symlink_metadata(path).map(|_| ());
    match is_there(path) {
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
        _ => return false,
    }
    let mut above = path.ancestors().skip(1).filter(|above| !above.as_os_str().is_empty());
    above.find(|above| is_there(above).is_ok()).is_none_or(Path::exists)
}

/// What changes about a file whenever it is written: when that was and how long it is, or that it is not there. It is
/// looked at without being read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileMark(Option<(SystemTime, u64)>);

impl FileMark {
    pub fn of(path: &Path) -> Self {
        let file = fs::metadata(path).ok();
        Self(file.and_then(|file| Some((file.modified().ok()?, file.len()))))
    }
}

/// When `path` was written last; `None` for one that is not there or does not say.
pub fn written_at(path: &Path) -> Option<UtcTimestamp> {
    let since = fs::metadata(path).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok().map(UtcTimestamp::from_epoch_millis)
}

fn temp_name(target: &Path, attempt: u32) -> Option<PathBuf> {
    let name = target.file_name()?.to_str()?;
    Some(target.with_file_name(format!(".{name}.tmp-{}-{attempt}", std::process::id())))
}

fn create_exclusive_temp(target: &Path) -> Result<(File, PathBuf), StorageFailure> {
    for attempt in 0..TEMP_ATTEMPTS {
        let candidate = temp_name(target, attempt).ok_or(StorageFailure::NotAFile)?;
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(file) => return Ok((file, candidate)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(classify(&error)),
        }
    }
    Err(StorageFailure::Other)
}

/// Atomically replaces `path` with `bytes`: exclusive temporary file in the same directory,
/// owner-only permissions first when confidential, write, file sync, rename, directory sync.
///
/// Failures before the rename are `Definite` (the old content is intact). A failure to make
/// the completed rename durable is `Ambiguous`: the caller verifies the persisted content.
pub fn write_durable(
    path: &Path,
    bytes: &[u8],
    confidentiality: Confidentiality,
    hardening: &dyn WriteHardening,
) -> Result<(), MutationFailure<StorageFailure>> {
    let failed = MutationFailure::definite;
    let parent = path.parent().ok_or_else(|| failed(StorageFailure::NotAFile))?;
    if let Ok(metadata) = fs::metadata(path)
        && !metadata.is_file()
    {
        return Err(failed(StorageFailure::NotAFile));
    }
    fs::create_dir_all(parent).map_err(|error| failed(classify(&error)))?;
    let (mut file, temp) = create_exclusive_temp(path).map_err(failed)?;
    let staged = (|| -> io::Result<()> {
        if confidentiality == Confidentiality::OwnerOnly {
            hardening.restrict_to_owner(&temp)?;
        }
        file.write_all(bytes)?;
        file.sync_all()
    })();
    drop(file);
    let replaced = staged.and_then(|()| fs::rename(&temp, path)).map_err(|error| classify(&error));
    if let Err(error) = replaced {
        let _ = fs::remove_file(&temp);
        return Err(failed(error));
    }
    hardening.sync_directory(parent).map_err(|_| MutationFailure::Ambiguous {
        correlation_id: path.display().to_string(),
        cause: AmbiguousCause::DurabilityUnconfirmed,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[derive(Default)]
    struct Recording {
        restricted: AtomicUsize,
        synced: AtomicUsize,
        fail_restrict: bool,
        fail_sync: bool,
    }

    impl WriteHardening for Recording {
        fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
            self.restricted.fetch_add(1, Ordering::SeqCst);
            if self.fail_restrict { Err(io::Error::from(ErrorKind::PermissionDenied)) } else { Ok(()) }
        }

        fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
            self.synced.fetch_add(1, Ordering::SeqCst);
            if self.fail_sync { Err(io::Error::from(ErrorKind::Other)) } else { Ok(()) }
        }
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("cp-storage-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn missing_file_reads_as_missing_and_creates_nothing() {
        let scratch = Scratch::new("missing");
        let target = scratch.0.join("nested").join("doc.json");
        assert_eq!(read_raw(&target), Ok(RawReadOutcome::Missing));
        assert!(!scratch.0.join("nested").exists());
    }

    #[test]
    fn corrupt_bytes_are_returned_verbatim_without_quarantine() {
        let scratch = Scratch::new("corrupt");
        let target = scratch.0.join("doc.json");
        fs::write(&target, b"{not json").unwrap();
        assert_eq!(read_raw(&target), Ok(RawReadOutcome::Bytes(b"{not json".to_vec())));
        assert_eq!(entries(&scratch.0), ["doc.json"]);
    }

    #[test]
    fn directories_are_not_read_as_files() {
        let scratch = Scratch::new("dir");
        assert_eq!(read_raw(&scratch.0), Err(StorageFailure::NotAFile));
    }

    #[test]
    fn durable_write_replaces_atomically_and_syncs_the_directory() {
        let scratch = Scratch::new("write");
        let target = scratch.0.join("doc.json");
        let hardening = Recording::default();
        write_durable(&target, b"one", Confidentiality::Ordinary, &hardening).unwrap();
        write_durable(&target, b"two", Confidentiality::OwnerOnly, &hardening).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"two");
        assert_eq!(hardening.restricted.load(Ordering::SeqCst), 1);
        assert_eq!(hardening.synced.load(Ordering::SeqCst), 2);
        assert_eq!(entries(&scratch.0), ["doc.json"], "no temporary file may remain");
    }

    #[test]
    fn failure_before_rename_is_definite_and_keeps_the_old_content() {
        let scratch = Scratch::new("definite");
        let target = scratch.0.join("doc.json");
        fs::write(&target, b"old").unwrap();
        let hardening = Recording { fail_restrict: true, ..Recording::default() };
        let failure = write_durable(&target, b"new", Confidentiality::OwnerOnly, &hardening).unwrap_err();
        assert_eq!(failure, MutationFailure::definite(StorageFailure::PermissionDenied));
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(entries(&scratch.0), ["doc.json"]);
    }

    #[test]
    fn unconfirmed_directory_sync_is_ambiguous_not_success() {
        let scratch = Scratch::new("ambiguous");
        let target = scratch.0.join("doc.json");
        let hardening = Recording { fail_sync: true, ..Recording::default() };
        let failure = write_durable(&target, b"new", Confidentiality::Ordinary, &hardening).unwrap_err();
        assert!(failure.is_ambiguous());
        assert_eq!(fs::read(&target).unwrap(), b"new");
    }

    #[test]
    fn writing_over_a_directory_is_refused() {
        let scratch = Scratch::new("over-dir");
        let target = scratch.0.join("sub");
        fs::create_dir_all(&target).unwrap();
        let failure = write_durable(&target, b"x", Confidentiality::Ordinary, &Recording::default()).unwrap_err();
        assert_eq!(failure, MutationFailure::definite(StorageFailure::NotAFile));
    }
}
